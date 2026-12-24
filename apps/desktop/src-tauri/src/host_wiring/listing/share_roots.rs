//! A share's folder shown at another of its roots: on Windows one pane can be on `Z:/docs` and one
//! on `//server/share/docs` (#1905), while the share reports a change at one spelling. Each pane
//! hears it at its own.

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic as _};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::{DirectoryChange, VolumeId, VolumeScheme};

/// Every other spelling of `folder` some pane shows, each with `change` spelled there. Empty for
/// anything but a share Windows reaches at several roots, and in memory only.
pub(super) fn at_other_roots(
    volume_id: &VolumeId,
    folder: &AppPath,
    change: &DirectoryChange,
) -> Vec<(AppPathBuf, DirectoryChange)> {
    if VolumeScheme::of(volume_id.as_str()) != VolumeScheme::Smb {
        return Vec::new();
    }
    let mut shown = crate::listing_host::listings().open_listing_paths(volume_id);
    shown.retain(|path| **path != *folder);
    if shown.is_empty() {
        return Vec::new();
    }
    let Some(roots) = crate::location::last_roots::share_root_move(volume_id.as_str()) else {
        return Vec::new();
    };
    let place = |path: &AppPath| {
        let text = path.wire().into_owned();
        roots.rebase(&text).unwrap_or(text)
    };
    let here = place(folder);
    shown.retain(|path| place(path) == here);
    shown
        .into_iter()
        .map(|path| {
            let change = spelled_in(&path, change);
            (path, change)
        })
        .collect()
}

/// `change` with its row in `folder`. A whole folder's rows are read again rather than respelled,
/// as is a row no path names there.
fn spelled_in(folder: &AppPath, change: &DirectoryChange) -> DirectoryChange {
    let row = |entry: &FileEntry| {
        let path = folder.join(&entry.name).ok()?;
        Some(FileEntry { path, ..entry.clone() })
    };
    let spelled = match change {
        DirectoryChange::Added(entry) => row(entry).map(DirectoryChange::Added),
        DirectoryChange::Modified(entry) => row(entry).map(DirectoryChange::Modified),
        DirectoryChange::Removed(name) => Some(DirectoryChange::Removed(name.clone())),
        DirectoryChange::Renamed { old_name, new_entry } => row(new_entry).map(|new_entry| DirectoryChange::Renamed {
            old_name: old_name.clone(),
            new_entry,
        }),
        DirectoryChange::Replaced { .. } | DirectoryChange::FullRefresh => None,
    };
    spelled.unwrap_or(DirectoryChange::FullRefresh)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listing_host::{directory_changed, listings};
    use crate::file_system::volume::manager::get_volume_manager;
    use crate::file_system::volume::manager::test_support::{RetiringVolume, root_on_any_host as app};
    use cmdr_listing::testing::TestListing;

    #[test]
    fn a_change_at_the_letter_reaches_a_pane_on_the_unc_root() {
        let id = cmdr_fs::volume::smb_volume_id("share-roots.testnas.local", 445, "public");
        let unc = "//share-roots.testnas.local/public";
        let manager = get_volume_manager();
        manager.register(&id, RetiringVolume::at("Z:/").0);
        manager.register_if_absent(&id, RetiringVolume::at(&format!("{unc}/")).0);
        let show = |path: &str, tag: &str| {
            TestListing::new()
                .volume(id.as_str())
                .path(app(path))
                .insert(listings(), tag)
        };
        let same = show(&format!("{unc}/docs"), "share-roots-same");
        let other = show(&format!("{unc}/other"), "share-roots-other");

        let row = FileEntry {
            path: app("Z:/docs/new.txt"),
            ..FileEntry::test_row("new.txt", "/new.txt", false, false)
        };
        directory_changed(&id, &app("Z:/docs"), DirectoryChange::Added(row));

        assert_eq!(same.entry_names(), ["new.txt"]);
        // Its path at the pane's own spelling. (Elsewhere a join folds the `//` no path there has.)
        #[cfg(windows)]
        assert_eq!(&*same.entries()[0].path.wire(), format!("{unc}/docs/new.txt"));
        assert!(other.entries().is_empty(), "another folder hears nothing");

        directory_changed(&id, &app("Z:/docs"), DirectoryChange::Removed("new.txt".into()));
        assert!(same.entries().is_empty());
        drop((same, other));
        manager.unregister(&id);
    }
}
