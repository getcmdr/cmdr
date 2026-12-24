//! Which engine a move with a link in it takes: a rename moves the link itself, so the disk the
//! link is on decides, ❌ never the one it leads to.

use std::fs;
use std::os::unix::fs::MetadataExt;

use super::test_support::run_same_fs_move;
use super::*;
use crate::event_sinks::CollectorEventSink;
use crate::testing::TestOperations;
use crate::types::ConflictResolution;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, symlink};

/// Moves `from/link` (to `target`) and `from/big.bin` into `to`, as the dispatcher sends them.
fn move_a_link_and_a_file(name: &str, target: &str) -> (TestDir, Arc<CollectorEventSink>, u64) {
    let engine = TestOperations::new();
    let dir = TestDir::new(name);
    let (from, to) = (dir.join("from"), dir.join("to"));
    fs::create_dir_all(&from).unwrap();
    fs::create_dir_all(&to).unwrap();
    symlink(target, from.join("link")).unwrap();
    fs::write(from.join("big.bin"), b"as good as big").unwrap();
    let inode = fs::metadata(from.join("big.bin")).unwrap().ino();
    let sources = [from.join("link"), from.join("big.bin")];
    let events = run_same_fs_move(&engine, &sources, &to, ConflictResolution::Stop, "op-link-engine").unwrap();
    (dir, events, inode)
}

fn assert_renamed(name: &str, target: &str) {
    let (dir, events, inode) = move_a_link_and_a_file(name, target);
    let landed = dir.join("to").join("big.bin");
    assert_eq!(
        fs::metadata(&landed).unwrap().ino(),
        inode,
        "the file was copied, not renamed"
    );
    assert_eq!(fs::read_link(dir.join("to").join("link")).unwrap(), Path::new(target));
    assert_eq!(fs::read_dir(dir.join("from")).unwrap().count(), 0, "both left");
    assert_eq!(
        fs::read_dir(dir.join("to")).unwrap().count(),
        2,
        "and nothing else landed"
    );
    // A staged move counts the bytes it copied; a rename carries none.
    assert_eq!(events.complete.lock_ignore_poison()[0].bytes_processed, 0);
}

#[test]
fn a_broken_link_among_the_items_leaves_a_move_on_one_disk_a_rename() {
    assert_renamed("link-engine-broken", "nowhere");
}

/// `/dev` is a filesystem of its own on every Unix (`rename_probe_tests.rs`).
#[test]
fn a_link_to_another_disk_leaves_a_move_on_one_disk_a_rename() {
    assert_renamed("link-engine-elsewhere", "/dev/null");
}

/// The other way round: a link on another disk that leads to the destination's can't be renamed
/// over, so it's copied, and the original goes.
#[test]
fn a_link_on_another_disk_that_leads_to_this_one_still_moves() {
    let dir = TestDir::new("link-engine-from-elsewhere");
    let to = dir.join("to");
    fs::create_dir_all(&to).unwrap();
    fs::write(dir.join("here.txt"), b"here").unwrap();
    // `/dev/shm`: the one other disk a test may write to, on Linux alone.
    let other = Path::new("/dev/shm");
    if !fs::metadata(other).is_ok_and(|there| there.dev() != fs::metadata(&to).unwrap().dev()) {
        return;
    }
    let Ok(elsewhere) = tempfile::tempdir_in(other) else {
        return;
    };
    let link = elsewhere.path().join("link");
    symlink(dir.join("here.txt"), &link).unwrap();

    run_same_fs_move(
        &TestOperations::new(),
        std::slice::from_ref(&link),
        &to,
        ConflictResolution::Stop,
        "op-link-engine-across",
    )
    .unwrap();

    assert_eq!(fs::read_link(to.join("link")).unwrap(), dir.join("here.txt"));
    assert!(fs::symlink_metadata(&link).is_err(), "the original goes");
    assert_eq!(
        fs::read(dir.join("here.txt")).unwrap(),
        b"here",
        "what it leads to stays"
    );
    assert_eq!(fs::read_dir(&to).unwrap().count(), 1, "no staging folder stays");
}
