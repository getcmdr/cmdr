//! Windows: a repo whose drive is pulled while its pack is mapped. The read that follows faults, the
//! view comes back as zeros, and the read answers `VolumeGone` instead of the process dying.
//!
//! `fault_guard_real_image.rs`' twin, on a virtual disk; it prints the skip marker without an
//! administrator's token.

use cmdr_fs::mapped_file_faults;
use cmdr_fs::testing::detachable_disk::DetachableDisk;
use cmdr_fs::volume::git_error::FriendlyGitErrorKind;

use crate::fault_guard::FaultWatch;
use crate::repo::RepoCache;
use crate::test_fixtures::{Fixture, git_cli, incompressible};

/// Big enough that most of the pack is still on the disk when it goes.
const BLOB_BYTES: usize = 8 * 1024 * 1024;

#[test]
fn reading_a_packed_blob_after_its_drive_was_pulled_answers_volume_gone() {
    let Some(mut disk) = DetachableDisk::attach_or_skip() else {
        return;
    };
    // First, as the app does at startup: only a pack mapped after this can be recovered.
    mapped_file_faults::install_test_handler();
    let dir = disk.root().join("repo");
    std::fs::create_dir(&dir).expect("make the repo dir");
    let mut fixture = Fixture::init(dir.clone());
    fixture.commit_file("README.md", b"hello\n", "initial");
    fixture.commit_file("big.bin", &incompressible(BLOB_BYTES), "the big one");
    git_cli(&dir, &["repack", "-a", "-d", "-q"]);
    drop(fixture);
    for entry in cmdr_fs::dir_read::read_dir(dir.join(".git/objects/pack")).expect("list the packs") {
        disk.forget_cached(&entry.expect("a pack file").path());
    }

    let cache = RepoCache::new();
    let (handle, root) = cache.discover(&dir).expect("open the repo on the disk");
    let blob_id = {
        let repo = handle.to_thread_local();
        // Reading HEAD's commit and tree maps the pack, as a walk in flight would have.
        let tree = repo.head_commit().expect("HEAD").tree().expect("its tree");
        tree.find_entry("big.bin").expect("the big blob").object_id()
    };

    disk.pull();

    let watch = FaultWatch::start();
    let read = crate::tree::read_blob(&handle, blob_id);
    assert!(
        watch.tripped(),
        "the pack's drive was gone, so its pages came back as zeros (the read answered {:?} bytes)",
        read.as_ref().map(Vec::len)
    );
    let refused = watch
        .vouch(&root, read)
        .expect_err("a blob read across a recovery is never handed out");
    assert_eq!(refused.kind, FriendlyGitErrorKind::VolumeGone);

    // The zeros stay in the view, and whether a later read meets one more dead page or only those is
    // up to what it reads. The handle says so either way.
    for late in [
        crate::repo_info(&handle, &root).map(|_| ()),
        crate::path_status(&handle, "big.bin", false).map(|_| ()),
        crate::list_status(&handle, &root).map(|_| ()),
    ] {
        let refused = late.expect_err("a read that starts after the recovery is refused too");
        assert_eq!(refused.kind, FriendlyGitErrorKind::VolumeGone);
    }

    drop(handle);
    assert!(
        cache.discover(&dir).is_err(),
        "the repo isn't there any more, and the dead handle isn't handed back in its place"
    );
    assert_eq!(cache.len(), 0, "the recovery emptied the cache");
}
