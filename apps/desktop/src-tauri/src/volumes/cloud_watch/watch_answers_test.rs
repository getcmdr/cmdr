//! What a LIVE watch on the cloud storage folder comes to. Hand-run on macOS
//! (`cmdr_fs::testing::watch_answers`); the rules are `cloud_watch.rs`'s own cells.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use super::*;
use crate::test_support::{TestDir, wait_until};

/// Each step waits for its own report, so it proves the watch heard it: a drive that comes, one
/// renamed (a sync client moving to another account's name), and one that goes.
#[cfg_attr(target_os = "macos", ignore = "arms a real FSEvents stream: run by hand")]
#[test]
fn a_drive_that_comes_changes_its_name_or_goes_is_heard() {
    let storage = TestDir::new("cloud-watch-answers");
    let told = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&told);
    let watch = CloudWatch::new(storage.to_path_buf(), move || {
        counter.fetch_add(1, Ordering::SeqCst);
    });
    assert!(watch.claim_arming());
    watch.arm_claimed();
    assert!(matches!(*watch.arm.lock_ignore_poison(), Arm::On(_)), "armed");

    let (drive, renamed) = (storage.join("OneDrive"), storage.join("OneDrive-Personal"));
    let heard = |times: usize, what: &str| {
        wait_until(Duration::from_secs(15), what, || told.load(Ordering::SeqCst) >= times);
    };
    std::fs::create_dir(&drive).expect("create");
    heard(1, "a new drive");
    std::fs::rename(&drive, &renamed).expect("rename");
    heard(2, "a renamed drive");
    std::fs::remove_dir(&renamed).expect("remove");
    heard(3, "a drive that left");
}
