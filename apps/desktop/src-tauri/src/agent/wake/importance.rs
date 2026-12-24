//! How much the folder a rollup describes matters, cached.
//!
//! ⚠️ **This runs on the WRITER thread, after the channel — ❌ never in `route()`.** `lookup` is
//! SQLite behind a shared cache, and `route()` runs on the live loop, which may touch neither a
//! lock nor a database.
//!
//! `ImportanceIndex::open` is already cheap (the connection is lazy and thread-local), so the
//! cost worth avoiding is the per-folder `lookup`, not the open. Folders repeat heavily across
//! batches, so a small map with a short TTL removes almost all of them, and a stale weight only
//! misprices one wake.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use cmdr_fs::volume::VolumeId;
use cmdr_index::importance::{ImportanceIndex, SignalSet, WeightLookup};
use cmdr_index::{IndexVolumeKind, ROOT_VOLUME_ID};

use super::FolderImportance;
use crate::location::store_path::to_store_path;

/// How long a looked-up weight stays good. A guess in the same class as the interest
/// thresholds: long enough that a burst in one folder costs one lookup, short enough that a
/// freshly scored folder starts counting within a minute.
const TTL: Duration = Duration::from_secs(60);

/// How many folders the cache remembers. Past this it is emptied rather than evicted one by
/// one: the entries expire together anyway, and an LRU here would be machinery for a map that
/// exists to skip a cheap query.
const MAX_ENTRIES: usize = 1_024;

const LOG_TARGET: &str = "agent::wake";

/// A per-volume, per-folder importance lookup with a short TTL. Owned by the writer thread, so
/// it needs no lock of its own.
pub struct ImportanceCache {
    data_dir: PathBuf,
    entries: HashMap<(VolumeId, String), (FolderImportance, Instant)>,
}

impl ImportanceCache {
    pub fn new(data_dir: PathBuf) -> Self {
        ImportanceCache {
            data_dir,
            entries: HashMap::new(),
        }
    }

    /// What the importance scorer says about `folder` on `volume_id`, from the cache when it
    /// can be and from the index otherwise.
    pub fn lookup(&mut self, volume_id: &VolumeId, folder: &str, now: Instant) -> FolderImportance {
        let key = (volume_id.clone(), folder.to_string());
        if let Some((importance, at)) = self.entries.get(&key)
            && now.duration_since(*at) < TTL
        {
            return *importance;
        }
        let importance = read_importance(&self.data_dir, volume_id, &StorePlace::of(volume_id), folder);
        if self.entries.len() >= MAX_ENTRIES {
            self.entries.clear();
        }
        self.entries.insert(key, (importance, now));
        importance
    }
}

/// What a volume's importance store needs to know to read a folder the tap names in full.
struct StorePlace {
    /// The volume's root, which its store's paths leave out (`/Volumes/backup`, `C:/`).
    /// `None` for a volume that went away: its folder then reads as it's spelled.
    root: Option<String>,
    /// Whose floor rules read a folder with no row.
    kind: IndexVolumeKind,
    /// ⚠️ `available_for(volume_id)`, ❌ not `SignalSet::all()`: a network volume degrades its
    /// signal set, and reading it with the full mask would redistribute the weights
    /// differently from the recompute that wrote them.
    available: SignalSet,
}

impl StorePlace {
    /// Where the running app has `volume_id`.
    fn of(volume_id: &VolumeId) -> Self {
        let root = if volume_id.as_str() == ROOT_VOLUME_ID {
            Some(cmdr_fs::mount_layout::boot_volume_root())
        } else {
            crate::file_system::volume::manager::get_volume_manager()
                .get(volume_id)
                .map(|volume| volume.root().wire().into_owned())
        };
        StorePlace {
            root,
            kind: crate::tools::resources::importance::floor_kind(volume_id),
            available: crate::tools::resources::importance::available_for(volume_id),
        }
    }
}

/// One uncached lookup.
///
/// The kind matters for a folder with no row: only the boot disk's `/Library` or `/tmp` is the
/// OS's, and flooring an external drive's own would mute it.
fn read_importance(
    data_dir: &std::path::Path,
    volume_id: &VolumeId,
    place: &StorePlace,
    folder: &str,
) -> FolderImportance {
    let index = ImportanceIndex::open(data_dir, volume_id, place.available).with_kind(place.kind);
    let in_store = place.root.as_deref().and_then(|root| to_store_path(folder, root));
    match index.lookup(in_store.as_deref().unwrap_or(folder)) {
        Ok(lookup) => from_weight_lookup(&lookup),
        Err(e) => {
            log::debug!(target: LOG_TARGET, "importance lookup for a wake rollup failed: {e}");
            // Unknown, not floored: an unreadable index says nothing about the folder, and
            // floored would silently mute a folder the scorer may rate highly.
            FolderImportance::Unknown
        }
    }
}

/// Map the index's answer variant for variant.
///
/// ⚠️ ❌ **Never through `score()`**, which collapses `Floored` and `Unscored` into the same
/// `0.0`. That collapse is right for ranking folders and wrong here: a project cloned five
/// minutes ago would then rank exactly like `node_modules`, and the agent would ignore every
/// new folder on the disk.
fn from_weight_lookup(lookup: &WeightLookup) -> FolderImportance {
    match lookup {
        WeightLookup::Scored(weight) => FolderImportance::Scored(weight.score.value()),
        WeightLookup::Floored(_) => FolderImportance::Floored,
        WeightLookup::Unscored => FolderImportance::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cmdr_fs::testing::test_volume_id;
    use cmdr_fs::volume::root_volume_id;

    /// ⚠️ The mapping that must not go through `score()`. `Unscored` is a folder the scorer has
    /// not REACHED; zero is a folder it looked at and rated junk, and the two want opposite
    /// behaviour from the agent.
    #[test]
    fn an_unscored_folder_is_unknown_rather_than_zero() {
        assert_eq!(from_weight_lookup(&WeightLookup::Unscored), FolderImportance::Unknown);
        assert_eq!(
            from_weight_lookup(&WeightLookup::Floored(
                cmdr_index::importance::FloorReason::NameDenylisted
            )),
            FolderImportance::Floored,
            "and a denylisted folder stays distinguishable from an unreached one"
        );
    }

    /// The tap names a folder in full and a store keeps it below its volume's root, so a
    /// lookup that skips the translation finds nothing, and every folder on an external drive
    /// or on Windows weighs the same, caches and `Documents` alike.
    #[test]
    fn a_folder_is_found_below_its_volumes_root() {
        use crate::tools::resources::importance::tests::{scored_signals, write_db};
        use cmdr_index::importance::PathClass;

        let now = 1_000_000;
        let dir = tempfile::tempdir().expect("temp dir");
        for (volume_id, kind, root) in [
            ("drive-backup", IndexVolumeKind::LocalExternal, "/Volumes/backup"),
            ("drive-e", IndexVolumeKind::LocalExternal, "E:/"),
            (ROOT_VOLUME_ID, IndexVolumeKind::Local, "C:/"),
            ("root-posix", IndexVolumeKind::Local, "/"),
        ] {
            write_db(
                dir.path(),
                volume_id,
                &[("/projects/cmdr", scored_signals(PathClass::ProjectRoot, now))],
                now,
            );
            let place = StorePlace {
                root: Some(root.to_string()),
                kind,
                available: SignalSet::all(),
            };
            let read = |below_root: &str| {
                let folder = format!("{}{below_root}", root.trim_end_matches('/'));
                read_importance(dir.path(), &test_volume_id(volume_id), &place, &folder)
            };
            assert!(
                matches!(read("/projects/cmdr"), FolderImportance::Scored(score) if score > 0.0),
                "{root}: {:?}",
                read("/projects/cmdr")
            );
            assert_eq!(read("/projects/cmdr/node_modules"), FolderImportance::Floored, "{root}");
            assert_eq!(read("/projects/new"), FolderImportance::Unknown, "{root}");
        }
    }

    /// `Library` and `ProgramData` at the top of an external drive are the user's own, and
    /// flooring one would keep every change in it from the agent.
    #[test]
    fn an_external_drives_own_folders_never_floor_as_the_oss() {
        let dir = tempfile::tempdir().expect("temp dir");
        let place = StorePlace {
            root: Some("/Volumes/backup".to_string()),
            kind: IndexVolumeKind::LocalExternal,
            available: SignalSet::all(),
        };
        for folder in ["/Volumes/backup/Library/x", "/Volumes/backup/ProgramData/x"] {
            assert_eq!(
                read_importance(dir.path(), &test_volume_id("drive-backup"), &place, folder),
                FolderImportance::Unknown,
                "{folder}"
            );
        }
    }

    /// The boot disk through the cache, spelled as this machine's tap spells it.
    #[test]
    fn a_boot_disk_folder_is_found_as_the_tap_spells_it() {
        use crate::tools::resources::importance::tests::{scored_signals, write_db};
        use cmdr_index::importance::PathClass;

        let dir = tempfile::tempdir().expect("temp dir");
        write_db(
            dir.path(),
            ROOT_VOLUME_ID,
            &[("/projects/cmdr", scored_signals(PathClass::ProjectRoot, 1_000_000))],
            1_000_000,
        );
        let folder = format!("{}projects/cmdr", cmdr_fs::mount_layout::boot_volume_root());
        let found = ImportanceCache::new(dir.path().to_path_buf()).lookup(&root_volume_id(), &folder, Instant::now());
        assert!(matches!(found, FolderImportance::Scored(_)), "{folder}: {found:?}");
    }

    /// A folder that repeats across a burst of batches costs one lookup, not one per batch.
    #[test]
    fn a_repeated_folder_is_answered_from_the_cache_inside_the_ttl() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut cache = ImportanceCache::new(dir.path().to_path_buf());
        let now = Instant::now();

        let first = cache.lookup(&test_volume_id("root"), "/Users/someone/Downloads", now);
        let again = cache.lookup(&test_volume_id("root"), "/Users/someone/Downloads", now + TTL / 2);

        assert_eq!(first, again);
        assert_eq!(cache.entries.len(), 1, "one entry, however many times it was asked");
    }

    /// Past the TTL the answer is taken fresh, so a volume that finishes scanning starts
    /// counting within the minute rather than at the next restart.
    #[test]
    fn an_expired_entry_is_looked_up_again() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut cache = ImportanceCache::new(dir.path().to_path_buf());
        let now = Instant::now();

        cache.lookup(&test_volume_id("root"), "/Users/someone/Downloads", now);
        let stamped_at = cache
            .entries
            .get(&(test_volume_id("root"), "/Users/someone/Downloads".to_string()))
            .expect("cached")
            .1;
        cache.lookup(
            &test_volume_id("root"),
            "/Users/someone/Downloads",
            now + TTL + Duration::from_secs(1),
        );
        let restamped_at = cache
            .entries
            .get(&(test_volume_id("root"), "/Users/someone/Downloads".to_string()))
            .expect("cached")
            .1;

        assert!(restamped_at > stamped_at, "the entry was refreshed, not served stale");
    }
}
