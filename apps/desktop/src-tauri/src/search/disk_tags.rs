//! Finder tags a search reads off the disk itself, and whether a drive's tags can answer at all.
//!
//! The index holds the tags of what it covers (`IndexStore::ids_by_tags`). A search of folders it
//! doesn't cover has only what a read found, and a read doesn't ask for tags (it would cost every
//! search what one in a hundred needs), so they're read here, entry by entry, for what passes the
//! rest of the query.

use cmdr_fs::entry::TagRef;
use cmdr_fs::finder_tags::{self, HOST_HAS_FINDER_TAGS};
use cmdr_fs::volume::VolumeId;
use cmdr_index::ROOT_VOLUME_ID;
use cmdr_index::store::IndexStore;

use super::live::CoverageKind;
use super::types::{SearchQuery, TagCoverage};
use super::volumes::LoadedVolume;
use crate::index_host::index;

/// Threads for a whole set of paths. Reading an attribute mostly waits, so a few go a long way.
const READERS: usize = 8;

/// Up to this many paths aren't worth starting a thread for.
const READ_INLINE: usize = 64;

/// Whether files on this volume carry Finder tags Cmdr can read off the disk: a real filesystem on
/// a Mac. A share or a phone goes through a client that has none.
pub(super) fn has_tags_on_disk(volume_id: &str) -> bool {
    HOST_HAS_FINDER_TAGS && is_local(volume_id).unwrap_or(false)
}

/// Whether the volume is a real filesystem here, or `None` when it isn't connected.
fn is_local(volume_id: &str) -> Option<bool> {
    match crate::file_system::volume::manager::get_volume_manager().get(volume_id) {
        Some(volume) => Some(volume.backend_kind() == cmdr_fs::volume::BackendKind::Local),
        None => (volume_id == ROOT_VOLUME_ID).then_some(true),
    }
}

/// One entry's tags, none when they can't be read. ❗ Never makes a cloud provider download it.
pub(super) fn read(path: &str) -> Vec<TagRef> {
    #[cfg(test)]
    if let Some(tags) = testing::tags_of(path) {
        return tags;
    }
    let Some(path) = crate::app_text::native(path) else {
        return Vec::new();
    };
    cmdr_fs::cloud_files::without_downloads(|| finder_tags::read_tags(&path)).unwrap_or_default()
}

/// The tags of many entries, in order.
///
/// On threads of their own: ❌ never rayon's, which every search scans on and a folder that hangs
/// would keep.
pub(super) fn read_all(paths: &[String]) -> Vec<Vec<TagRef>> {
    if paths.len() <= READ_INLINE {
        return paths.iter().map(|path| read(path)).collect();
    }
    let share = paths.len().div_ceil(READERS);
    std::thread::scope(|scope| {
        let readers: Vec<_> = paths
            .chunks(share)
            .map(|paths| {
                (
                    paths.len(),
                    scope.spawn(|| paths.iter().map(|path| read(path)).collect()),
                )
            })
            .collect();
        readers
            .into_iter()
            .flat_map(|(count, reader)| reader.join().unwrap_or_else(|_| vec![Vec::new(); count]))
            .collect()
    })
}

/// Whether the tags of the volume could answer `query`. `loaded` is its index, if it has one.
pub(super) fn coverage(query: &SearchQuery, volume_id: &str, loaded: Option<&LoadedVolume>) -> TagCoverage {
    if query.tags.is_empty() {
        return TagCoverage::AllRead;
    }
    let all_read = loaded.map(|loaded| match loaded.pool.with_conn(IndexStore::all_tags_read) {
        Ok(Ok(all_read)) => all_read,
        Ok(Err(e)) => {
            log::warn!("search: couldn't ask '{volume_id}' whether its tags are read: {e}");
            false
        }
        Err(e) => {
            log::warn!("search: couldn't ask '{volume_id}' whether its tags are read: {e}");
            false
        }
    });
    let is_live = index().read_pool(&VolumeId::from_wire(volume_id)).is_some();
    judge(HOST_HAS_FINDER_TAGS, is_local(volume_id), all_read, is_live)
}

/// What `says` of the drive comes to for one search's scope: folders the index doesn't cover have
/// their tags read off the disk (`has_tags`), so a scope that is all such folders misses nothing.
pub(super) fn in_scope(says: TagCoverage, kind: CoverageKind, has_tags: bool) -> TagCoverage {
    match kind {
        CoverageKind::Live if has_tags => TagCoverage::AllRead,
        CoverageKind::Live | CoverageKind::Covered | CoverageKind::Mixed => says,
    }
}

/// `is_local` is `None` for a drive that isn't connected, `all_read` for one without an index.
/// `is_live`: the index is running, so its tag pass is too.
fn judge(host_has_tags: bool, is_local: Option<bool>, all_read: Option<bool>, is_live: bool) -> TagCoverage {
    match (host_has_tags, is_local, all_read) {
        (false, ..) | (_, Some(false), _) => TagCoverage::NotKept,
        // Its index is all there is, and only a drive that was local ever has every tag read.
        (_, None, Some(true)) => TagCoverage::AllRead,
        // Unplugged while its tags were being read, or a share, which has none: the index doesn't say
        // which, and "some can be missing" is true of both.
        (_, None, Some(false)) => TagCoverage::PartlyRead,
        (_, None, None) => TagCoverage::NotKept,
        (_, Some(true), Some(false)) if is_live => TagCoverage::StillReading,
        // A kept index with indexing off: nothing is going to read the rest.
        (_, Some(true), Some(false)) => TagCoverage::PartlyRead,
        // Without an index everything is read off the disk, tags included.
        (_, Some(true), _) => TagCoverage::AllRead,
    }
}

/// Tags for the files of an in-memory drive, which has no disk to read them from.
#[cfg(test)]
pub(super) mod testing {
    use std::collections::HashMap;
    use std::sync::{LazyLock, Mutex};

    use cmdr_fs::entry::TagRef;

    use crate::ignore_poison::IgnorePoison;

    static TAGS: LazyLock<Mutex<HashMap<String, Vec<TagRef>>>> = LazyLock::new(Mutex::default);

    /// From now on, `path` carries `tag`. Keyed by path, so two drives' tests don't meet.
    pub(in crate::search) fn tag(path: &str, tag: &str) {
        let tag = TagRef {
            name: tag.to_string(),
            color: 0,
        };
        TAGS.lock_ignore_poison().entry(path.to_string()).or_default().push(tag);
    }

    pub(super) fn tags_of(path: &str) -> Option<Vec<TagRef>> {
        TAGS.lock_ignore_poison().get(path).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drive_answers_by_tag_only_once_its_tags_are_read_and_a_server_never_does() {
        use TagCoverage::{AllRead, NotKept, PartlyRead, StillReading};
        for (is_local, all_read, is_live, says) in [
            (Some(true), Some(true), true, AllRead),
            (Some(true), Some(true), false, AllRead),
            (Some(true), Some(false), true, StillReading),
            // Indexing is off for it, so nothing is reading, but the kept index can hold some tags.
            (Some(true), Some(false), false, PartlyRead),
            (Some(true), None, false, AllRead),
            (Some(false), Some(false), true, NotKept),
            (Some(false), None, false, NotKept),
            (None, Some(true), false, AllRead),
            // Unplugged during the tag pass: what it read before is found.
            (None, Some(false), false, PartlyRead),
            (None, None, false, NotKept),
        ] {
            assert_eq!(
                judge(true, is_local, all_read, is_live),
                says,
                "{is_local:?}, {all_read:?}, {is_live}"
            );
            assert_eq!(judge(false, is_local, all_read, is_live), NotKept);
        }
    }

    /// Folders the index doesn't cover have their tags read off the disk during the search, so what
    /// the index lacks is no reason for a line about it.
    #[test]
    fn a_search_that_reads_its_whole_scope_off_the_disk_misses_no_tag() {
        use TagCoverage::{AllRead, NotKept, PartlyRead, StillReading};
        for says in [AllRead, StillReading, PartlyRead, NotKept] {
            assert_eq!(in_scope(says, CoverageKind::Live, true), AllRead);
            assert_eq!(in_scope(says, CoverageKind::Live, false), says);
            assert_eq!(in_scope(says, CoverageKind::Covered, true), says);
            assert_eq!(in_scope(says, CoverageKind::Mixed, true), says);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn many_paths_come_back_in_order_and_a_missing_one_has_none() {
        let dir = crate::test_support::TestDir::new("search-disk-tags");
        let paths: Vec<String> = (0..200)
            .map(|n| {
                let path = dir.join(format!("{n}.txt"));
                if n % 7 != 0 {
                    std::fs::write(&path, "").expect("a file");
                    let tag = TagRef {
                        name: format!("Tag {n}"),
                        color: 0,
                    };
                    cmdr_fs::testing::metadata_fixture::set_finder_tags(&path, &[tag]);
                }
                path.to_string_lossy().into_owned()
            })
            .collect();
        for (n, tags) in read_all(&paths).into_iter().enumerate() {
            let names: Vec<String> = tags.into_iter().map(|tag| tag.name).collect();
            let expected = if n % 7 == 0 { vec![] } else { vec![format!("Tag {n}")] };
            assert_eq!(names, expected);
        }
    }
}
