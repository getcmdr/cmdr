//! Whether a folder's contents add up to more than the drive's Recycle Bin takes: what tells
//! a folder that's too big from a damaged bin, since Windows' Shell refuses both alike.
//! Windows' arm asks; it's plain file reading, so every OS tests it.

use std::path::Path;
use std::time::Duration;

use cmdr_fs::dir_read::walk_sizes;

/// How long the adding up may take: it runs after a refusal the person waits on, and only
/// decides which words they read. By the clock, ❌ never by a count of entries: the sizes come off
/// the folders' listings, fast on an SSD and slow on a spinning disk.
#[cfg_attr(
    any(target_os = "macos", target_os = "linux"),
    allow(dead_code, reason = "only Windows' arm runs it against the clock")
)]
pub(super) const WEIGHING_TIME: Duration = Duration::from_secs(3);

/// What adding a folder up said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FolderWeight {
    /// Everything in it was read, and it isn't more than the limit.
    Fits,
    /// What was read is more than the limit already.
    PastLimit,
    /// ❗ Time ran out, or something in it couldn't be read, before it passed the limit. ❌ Never
    /// a reason to call the bin damaged: advice to empty it would cost what's in there.
    Unknown,
}

/// Adds up the folder at `folder` until it passes `limit` bytes or `out_of_time` says so, asked
/// once per entry. A link counts for nothing, ❌ never as what it leads to.
pub(super) fn weigh(folder: &Path, limit: u64, mut out_of_time: impl FnMut() -> bool) -> FolderWeight {
    let mut bytes = 0_u64;
    let mut read_all = true;
    let mut walk = walk_sizes(folder).min_depth(1);
    for entry in &mut walk {
        if out_of_time() {
            return FolderWeight::Unknown;
        }
        let Ok(entry) = entry else {
            read_all = false;
            continue;
        };
        if entry.file_type().is_dir() || entry.path_is_symlink() {
            continue;
        }
        match entry.sized() {
            Ok(sized) => bytes = bytes.saturating_add(sized.len()),
            Err(_) => read_all = false,
        }
        if bytes > limit {
            return FolderWeight::PastLimit;
        }
    }
    if read_all && walk.unreached().is_empty() {
        FolderWeight::Fits
    } else {
        FolderWeight::Unknown
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use cmdr_fs::testing::{TestDir, skip_without_symlinks, symlink};

    use super::*;

    /// `deep/` holds 30 bytes over three levels.
    fn thirty_bytes() -> TestDir {
        let dir = TestDir::new("folder_weight");
        fs::create_dir_all(dir.join("deep/er")).unwrap();
        for name in ["deep/a", "deep/er/b", "deep/er/c"] {
            fs::write(dir.join(name), [0; 10]).unwrap();
        }
        dir
    }

    #[test]
    fn a_folder_is_past_the_limit_only_with_more_bytes_than_it() {
        let dir = thirty_bytes();
        let deep = dir.join("deep");
        assert_eq!(weigh(&deep, 29, || false), FolderWeight::PastLimit);
        assert_eq!(weigh(&deep, 30, || false), FolderWeight::Fits);
    }

    /// ❗ Cut short, it's not known to fit, so nothing may blame the bin for it.
    #[test]
    fn a_folder_nobody_finished_adding_up_is_unknown() {
        let dir = thirty_bytes();
        let mut looks = 0;
        let weight = weigh(&dir.join("deep"), 30, || {
            looks += 1;
            looks > 2
        });
        assert_eq!((weight, looks), (FolderWeight::Unknown, 3), "it stops at once");
        assert_eq!(weigh(&dir.join("gone"), 30, || false), FolderWeight::Unknown);
    }

    #[test]
    fn a_link_weighs_nothing() {
        if skip_without_symlinks() {
            return;
        }
        let dir = thirty_bytes();
        fs::create_dir(dir.join("links")).unwrap();
        symlink(dir.join("deep/a"), dir.join("links/file")).unwrap();
        symlink(dir.join("deep"), dir.join("links/folder")).unwrap();
        assert_eq!(weigh(&dir.join("links"), 0, || false), FolderWeight::Fits);
    }
}
