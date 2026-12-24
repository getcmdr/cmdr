//! The one Recycle Bin answer (#1332): the volume over a folder answers `has_trash` from it, a
//! share has none, and both spellings of a path read the same drive.

use std::path::Path;

use cmdr_fs::testing::{AppTestDir, SKIP_MARKER, TestDir};
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{MountClass, Volume};

use super::{drive_bin, folders_open, strictest_limit, user_sid};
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

/// A bin whose folders are damaged is told apart from one that works or isn't made yet, without
/// asking the Shell: it answers a damaged one with a dialog of its own ("Do you want to empty the
/// Recycle Bin for this drive?"), whatever flags it's given.
#[test]
#[expect(clippy::print_stderr, reason = "a skip says why")]
fn a_bin_with_damaged_folders_doesnt_open() {
    let dir = TestDir::new("win_recycle_bin_damaged");
    let sid = user_sid().expect("a process runs as somebody");
    assert!(sid.starts_with("S-1-"), "{sid}");
    let bin = dir.join("$RECYCLE.BIN");
    let own = bin.join(&sid);

    assert!(folders_open(&bin, &sid), "no bin yet: Windows makes one");
    std::fs::write(&bin, "x").unwrap();
    assert!(!folders_open(&bin, &sid), "a file where the bin belongs");
    std::fs::remove_file(&bin).unwrap();
    std::fs::create_dir(&bin).unwrap();
    assert!(folders_open(&bin, &sid), "nobody recycled anything here yet");
    std::fs::write(&own, "x").unwrap();
    assert!(!folders_open(&bin, &sid), "a file where the person's folder belongs");
    std::fs::remove_file(&own).unwrap();
    std::fs::create_dir(&own).unwrap();
    assert!(folders_open(&bin, &sid), "a working bin");

    let icacls = |args: &[&str]| {
        let out = std::process::Command::new("icacls").arg(&own).args(args).output();
        assert!(out.expect("run icacls").status.success(), "icacls {args:?}");
    };
    icacls(&["/inheritance:r", "/grant", "*S-1-5-18:F"]);
    let opens = folders_open(&bin, &sid);
    // An SSH session's token has the backup rights switched on, which walk past any permission.
    // The app's never has.
    let ignores_permissions = cmdr_fs::dir_read::read_dir(&own).is_ok();
    icacls(&["/reset"]);
    if ignores_permissions {
        eprintln!("{SKIP_MARKER}this process may open any folder, whatever its permissions");
        return;
    }
    assert!(!opens, "a folder the person has no right to");
}

#[test]
fn the_runners_own_bin_opens() {
    let dir = TestDir::new("win_recycle_bin_opens");
    let bin = drive_bin(&dir).expect("a fixed disk keeps a bin");
    // The right folder on the right drive: any other path would read as a bin not made yet.
    let drive = dir.components().next().expect("an absolute temp path");
    assert_eq!(
        bin.folder().as_os_str(),
        format!(r"{}\$RECYCLE.BIN", drive.as_os_str().display()).as_str()
    );
    assert!(bin.opens());
}
