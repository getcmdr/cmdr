//! The macOS arm's refusal narrowing, for the cloud-drive case (cmdr-reports#164).

use super::*;
use cmdr_fs::testing::TestDir;
use std::fs;

fn test_dir(name: &str) -> TestDir {
    TestDir::new(name)
}

#[test]
fn a_cloud_drive_permission_refusal_reads_as_the_cloud_drives() {
    let dir = test_dir("trash_cloud_refusal");
    let file = dir.join("report.txt");
    fs::write(&file, "content").unwrap();

    assert_eq!(
        refine_permission_refusal(&file, TrashRefusalKind::NotPermitted, true),
        TrashRefusalKind::CloudDriveRefused
    );
    // A File Provider answers 3328 from run to run for the same item.
    assert_eq!(
        refine_permission_refusal(&file, TrashRefusalKind::NoTrashForVolume, true),
        TrashRefusalKind::CloudDriveRefused
    );
}

#[test]
fn outside_a_cloud_drive_a_missing_trash_keeps_its_own_reason() {
    let dir = test_dir("trash_no_trash_outside_cloud");
    let file = dir.join("report.txt");
    fs::write(&file, "content").unwrap();

    assert_eq!(
        refine_permission_refusal(&file, TrashRefusalKind::NoTrashForVolume, false),
        TrashRefusalKind::NoTrashForVolume
    );
    // `~/.Trash` takes our writes, so a plain 513 stays a permission refusal.
    assert_eq!(
        refine_permission_refusal(&file, TrashRefusalKind::NotPermitted, false),
        TrashRefusalKind::NotPermitted
    );
}

#[test]
fn a_locked_cloud_item_still_reads_as_locked() {
    let dir = test_dir("trash_cloud_locked");
    let file = dir.join("locked.txt");
    fs::write(&file, "content").unwrap();
    let lock = |flag: &str| {
        let done = std::process::Command::new("chflags").arg(flag).arg(&file).status();
        assert!(done.is_ok_and(|status| status.success()), "chflags {flag}");
    };
    lock("uchg");
    let reason = refine_permission_refusal(&file, TrashRefusalKind::NotPermitted, true);
    lock("nouchg");

    assert_eq!(reason, TrashRefusalKind::Locked);
}

/// A manual check against a real cloud drive, since only a File Provider can refuse
/// like this (cmdr-reports#164, #166). Point `CMDR_TRASH_FOREIGN_CLOUD_FILE` at a
/// file another app made inside `~/Library/CloudStorage/OneDrive-*` or iCloud Drive
/// (an online-only one too, `brctl evict`), and run this test binary from an app
/// bundle that is its own responsible process (`open -W -n X.app --env … --stdout …
/// --args --ignored --exact <this test>`): a shell-launched process inherits the
/// terminal's access, and the gate then lets `trashItemAtURL` through. (Ran green
/// on macOS 27.2.1 for a downloaded iCloud file, into `~/.Trash`, and an online-only
/// one, into iCloud's trash still online-only, 2026-12-18.)
#[test]
#[ignore = "needs a real cloud drive and a file another app made"]
fn a_foreign_cloud_drive_file_still_reaches_the_trash() {
    // allowed-native-text: the OS's own path, from the environment the run was given
    let Some(path) = std::env::var_os("CMDR_TRASH_FOREIGN_CLOUD_FILE").map(PathBuf::from) else {
        return;
    };
    let in_trash = move_to_trash_with(&path, FinderFallback::Off, &NoPersonWait).expect("a fallback route takes it");
    let in_trash = in_trash.path().expect("the route says where it landed");
    assert!(in_trash.exists(), "it's in the trash");
    assert!(!path.exists(), "it left the cloud drive");
}
