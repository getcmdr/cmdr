//! Which switcher rows share a physical disk, so a row can offer "Eject all". How far one eject
//! reaches is the eject's own question (`volume_lifecycle/eject/disk_reach.rs`).

use super::disk_target::{self, Resolution};
use crate::discovery::LocationInfo;

/// Sets `shares_disk_with_others` on every row whose disk another row also sits on. `disk_of`
/// answers `None` for a row it can't place, which then shares with nobody: its Eject still decides
/// for itself from a fresh read, so all this costs is the "Eject all" item.
///
/// ❗ Asks only when two rows could share, so the usual listing (one external drive, or none) does
/// no IOKit walk at all. A listing runs on every `volumes-changed`.
pub fn mark_shared_disks(rows: &mut [LocationInfo], disk_of: impl Fn(&str) -> Option<u64>) {
    let candidates: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| {
            row.is_ejectable && matches!(row.category, crate::discovery::LocationCategory::AttachedVolume)
        })
        // A share is ejectable (it unmounts) but sits on no disk, and asking about a dead one can
        // hang.
        .filter(|(_, row)| !crate::discovery::is_network_fs_type(row.fs_type.as_deref()))
        .map(|(index, _)| index)
        .collect();
    if candidates.len() < 2 {
        return;
    }
    let disks: Vec<Option<u64>> = candidates.iter().map(|&index| disk_of(&rows[index].path)).collect();
    for (position, &index) in candidates.iter().enumerate() {
        let Some(disk) = disks[position] else { continue };
        rows[index].shares_disk_with_others = disks
            .iter()
            .enumerate()
            .any(|(other, other_disk)| other != position && *other_disk == Some(disk));
    }
}

/// The disk under a row's mount, for [`mark_shared_disks`].
pub fn disk_at(mount_path: &str) -> Option<u64> {
    match disk_target::resolve(mount_path) {
        Resolution::Disk(target) => Some(target.key),
        Resolution::Gone | Resolution::NoDisk => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::LocationCategory;

    fn row(path: &str, is_ejectable: bool) -> LocationInfo {
        LocationInfo {
            is_ejectable,
            path: path.to_string(),
            category: LocationCategory::AttachedVolume,
            ..crate::discovery::location_for_test()
        }
    }

    #[test]
    fn only_rows_on_one_disk_share_it() {
        let mut rows = [
            row("/Volumes/A", true),
            row("/Volumes/B", true),
            row("/Volumes/Elsewhere", true),
            row("/Volumes/Unplaced", true),
            row("/Volumes/Fixed", false),
        ];
        mark_shared_disks(&mut rows, |path| match path {
            "/Volumes/A" | "/Volumes/B" | "/Volumes/Fixed" => Some(1),
            "/Volumes/Elsewhere" => Some(2),
            _ => None,
        });
        let shares: Vec<bool> = rows.iter().map(|row| row.shares_disk_with_others).collect();
        assert_eq!(shares, [true, true, false, false, false]);
    }

    #[test]
    fn a_network_mount_sits_on_no_disk() {
        // A share is ejectable (it unmounts), but it has no disk to share, and asking
        // DiskArbitration about a dead one can stall the listing's deadline.
        let share = |path: &str| LocationInfo {
            fs_type: Some("smbfs".to_string()),
            ..row(path, true)
        };
        let mut rows = [share("/Volumes/public"), share("/Volumes/photos")];
        mark_shared_disks(&mut rows, |_| panic!("a network mount has no disk to ask about"));
        assert!(rows.iter().all(|row| !row.shares_disk_with_others));
    }

    #[test]
    fn a_lone_ejectable_row_asks_nothing() {
        let mut rows = [row("/Volumes/A", true), row("/Volumes/Fixed", false)];
        mark_shared_disks(&mut rows, |_| panic!("one candidate can't share a disk"));
        assert!(!rows[0].shares_disk_with_others);
    }
}
