use super::*;
use crate::test_support::{TestDir, wait_until};
use std::fs;
use std::time::Instant;

const AS_GUEST: &str = "smb-share:server=testnas.local,share=public";
const AS_ACCOUNT: &str = "smb-share:server=testnas.local,share=public,user=test_user_1";

/// A stand-in for `/run/user/<uid>/gvfs` with `shares` mounted, and its path.
fn gvfs_with(label: &str, shares: &[&str]) -> (TestDir, String) {
    let dir = TestDir::new(label);
    for share in shares {
        fs::create_dir(dir.join(share)).unwrap();
    }
    let path = dir.to_str().expect("a scratch path is Unicode").to_string();
    (dir, path)
}

/// #2270: the mount table lists no GVFS share, so asking it called every mounted one gone, and
/// an unmount answered "done" without running.
#[test]
fn a_share_is_mounted_for_as_long_as_its_folder_is_listed() {
    let (dir, path) = gvfs_with("gvfs-shares-mounted", &[AS_GUEST]);
    let share = format!("{path}/{AS_GUEST}");
    assert_eq!(is_mounted(&share), Some(true));

    fs::remove_dir(dir.join(AS_GUEST)).unwrap();
    assert_eq!(is_mounted(&share), Some(false));
}

/// Mounted as a guest and with an account, one share is two mounts, and each answers for itself.
#[test]
fn a_share_mounted_twice_answers_per_mount() {
    let (dir, path) = gvfs_with("gvfs-shares-twice", &[AS_GUEST, AS_ACCOUNT]);
    fs::remove_dir(dir.join(AS_GUEST)).unwrap();
    assert_eq!(is_mounted(&format!("{path}/{AS_GUEST}")), Some(false));
    assert_eq!(is_mounted(&format!("{path}/{AS_ACCOUNT}")), Some(true));
}

#[test]
fn a_folder_that_cant_be_read_says_nothing_about_its_shares() {
    let dir = TestDir::new("gvfs-shares-unreadable");
    let not_a_folder = dir.join("gvfs");
    fs::write(&not_a_folder, b"").unwrap();
    assert_eq!(is_mounted(&format!("{}/{AS_GUEST}", not_a_folder.display())), None);
}

/// A frozen `gvfsd-fuse` never answers. The first question costs the limit, the next ones
/// nothing, and once the daemon is back so are the answers.
#[test]
fn a_read_that_hangs_costs_one_wait_and_heals() {
    let reads = BoundedReads::new();
    let limit = Duration::from_millis(50);
    let (thaw, frozen) = mpsc::channel::<()>();

    assert_eq!(reads.run(limit, move || frozen.recv().is_ok()), None);
    let asked_again = Instant::now();
    assert_eq!(
        reads.run(Duration::from_secs(60), || panic!("this would hang too")),
        None::<()>
    );
    assert!(asked_again.elapsed() < Duration::from_secs(1), "no second wait");

    drop(thaw);
    wait_until(Duration::from_secs(5), "the stuck read to end", || {
        reads.run(Duration::from_secs(5), || 7) == Some(7)
    });
}
