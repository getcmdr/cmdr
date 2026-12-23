//! The one Recycle Bin answer (#1332): the volume over a folder answers `has_trash` from it, a
//! share has none, and both spellings of a path read the same drive.

use std::path::Path;

use cmdr_fs::testing::{AppTestDir, TestDir};
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{MountClass, Volume};

use super::{drive_bin, strictest_limit};
use crate::LocalWindowsVolume;
use crate::test_support::volume_at;

fn has_recycle_bin(path: &Path) -> bool {
    drive_bin(path).is_some()
}

/// The runner's temp folder is on a fixed disk with its bin on (the Recycle Bin arm's cells
/// recycle there), so its volume has a trash, and says so from the same answer.
#[test]
fn a_volume_on_a_fixed_drive_has_the_drives_recycle_bin() {
    let dir = AppTestDir::new("win_recycle_bin_fixed");

    assert!(has_recycle_bin(dir.native()), "a fixed disk with its bin on keeps one");
    assert!(volume_at(&dir).has_trash(), "and its volume says so");
    assert!(
        drive_bin(dir.native())
            .and_then(|bin| bin.limit_bytes())
            .is_some_and(|limit| limit > 0)
    );
}

/// The machine's `RecycleBinSize` counts beside the user's own: a file between the two would be
/// deleted for good if the looser one won.
#[test]
fn the_strictest_limit_set_anywhere_is_the_one_a_file_is_held_to() {
    const GIB: u64 = 1 << 30;
    let limit = |max_capacity, percents: &[u32]| strictest_limit(100 * GIB, max_capacity, percents.iter().copied());

    assert_eq!(limit(None, &[]), 5 * GIB, "nothing written yet");
    assert_eq!(limit(Some(2048), &[]), 2 * GIB, "Explorer's own setting");
    assert_eq!(limit(Some(2048), &[1]), GIB, "a policy below it");
    assert_eq!(limit(Some(512), &[1]), GIB / 2, "a policy above it");
    assert_eq!(limit(None, &[50, 1]), GIB, "the machine's policy below the user's");
    assert_eq!(limit(None, &[1, 50]), GIB, "the user's below the machine's");
}

#[test]
fn both_spellings_read_the_same_drive() {
    let dir = TestDir::new("win_recycle_bin_spellings");
    let forward = dir.to_str().expect("a Unicode temp path").replace('\\', "/");

    assert_eq!(has_recycle_bin(Path::new(&forward)), has_recycle_bin(&dir));
}

/// The admin share reaches `C:` over SMB, which keeps no Recycle Bin: the Shell would delete
/// through it for good. A share's volume says no without asking the drive.
#[test]
fn a_share_has_no_recycle_bin() {
    assert!(!has_recycle_bin(Path::new(r"\\localhost\C$\Windows")));
    assert!(drive_bin(Path::new("//localhost/C$/Windows")).is_none());
    let share = LocalWindowsVolume::on_mount(
        "share",
        r"\\localhost\C$\",
        MountClass::SmbShare,
        VolumeHost::detached(),
    );
    assert!(!share.has_trash());
}
