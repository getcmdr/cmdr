//! A rescan whose own folder is gone (#2020): macOS drops events in a burst, and the
//! removal of the deleted tree's root can be one of them. The rescans the burst queued
//! are then the only thing left that can notice.
//!
//! Each "reaps" case has its "keeps" twin: a drive that left, a folder nobody may read,
//! and a volume renamed away all fail a listing too, and none of them is a deletion.

use super::*;
use crate::indexing::host::volumes::{FakeVolumeProvider, MountIdentity, VolumeProvider, install_for_test};
use crate::indexing::paths::app_text::native_text;
use cmdr_fs::testing::{test_volume_id, wait_until};
use std::sync::Arc;

/// `projects/doomed/deps/pkg/index.js` beside `projects/kept/a.txt`, on disk and indexed.
struct Indexed {
    base: tempfile::TempDir,
    space: IndexPathSpace,
    work: VolumeWork,
    writer: IndexWriter,
    conn: Connection,
    _db_dir: tempfile::TempDir,
}

impl Indexed {
    fn new(space_for: impl FnOnce(&Path) -> IndexPathSpace, work: VolumeWork) -> Self {
        let base = non_excluded_tempdir();
        let projects = base.path().join("projects");
        std::fs::create_dir_all(projects.join("doomed/deps/pkg")).unwrap();
        std::fs::create_dir_all(projects.join("kept")).unwrap();
        std::fs::write(projects.join("doomed/deps/pkg/index.js"), "x").unwrap();
        std::fs::write(projects.join("kept/a.txt"), "x").unwrap();

        let (writer, db_dir, conn) = setup_test_writer();
        let space = space_for(base.path());
        if space.is_boot_disk() {
            ensure_path_in_db(&writer.db_path(), &native_text(base.path()), &writer);
        }
        reconcile_subtree(base.path(), &space, &conn, &writer, &work, None).expect("index the tree");
        writer.flush_blocking().unwrap();
        let indexed = Self {
            base,
            space,
            work,
            writer,
            conn,
            _db_dir: db_dir,
        };
        assert!(
            indexed.holds("projects/doomed/deps/pkg/index.js"),
            "precondition: indexed"
        );
        indexed
    }

    fn on_the_boot_disk() -> Self {
        Self::new(|_| IndexPathSpace::root(), VolumeWork::for_test(&root_volume_id()))
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.base.path().join(relative)
    }

    fn holds(&self, relative: &str) -> bool {
        let absolute = self.space.absolute(&native_text(&self.path(relative)));
        self.space.resolve_abs(&self.conn, &absolute).unwrap().is_some()
    }

    /// Run the queue over `anchor`, the way a burst's rescan does.
    fn rescan(&self, anchor: &str) {
        let mut reconciler = EventReconciler::new_for(
            self.work.volume_id().clone(),
            self.space.clone(),
            self.work.child(crate::indexing::hold::HoldKind::LiveLoop),
        );
        reconciler.switch_to_live();
        reconciler.disable_rescan_throttle_for_test();
        reconciler.queue_must_scan_sub_dirs(self.path(anchor), &self.writer);
        wait_until(Duration::from_secs(30), "the rescan queue to drain", || {
            !reconciler.is_rescan_active_for_test() && reconciler.pending_rescans_snapshot().is_empty()
        });
        self.writer.flush_blocking().unwrap();
    }
}

/// The field case: only a rescan deep inside the deleted tree is left to notice, and the
/// whole tree goes, up to the last folder that's still there.
#[test]
fn a_rescan_whose_folder_is_gone_takes_the_whole_deleted_tree() {
    let tree = Indexed::on_the_boot_disk();
    cmdr_fs::dir_read::remove_dir_all(tree.path("projects/doomed")).unwrap();
    tree.rescan("projects/doomed/deps/pkg");

    assert!(!tree.holds("projects/doomed"), "the deleted tree is still listed");
    assert!(tree.holds("projects/kept/a.txt"), "what's beside it stays");
    tree.writer.shutdown();
}

/// The anchor itself needn't be indexed for what's above it to be stale.
#[test]
fn a_rescan_of_an_unindexed_folder_still_notices_the_deleted_tree_above_it() {
    let tree = Indexed::on_the_boot_disk();
    cmdr_fs::dir_read::remove_dir_all(tree.path("projects/doomed")).unwrap();
    tree.rescan("projects/doomed/new/never-indexed");

    assert!(!tree.holds("projects/doomed"));
    assert!(tree.holds("projects/kept/a.txt"));
    tree.writer.shutdown();
}

/// ❗ An unplugged drive can leave its empty mount folder behind, which lists fine and
/// holds nothing. Its files are not deleted.
#[test]
fn a_drive_that_left_keeps_every_row() {
    const DRIVE: MountIdentity = MountIdentity::from_raw(0x2020_D15C);
    let _serialized = crate::indexing::handle::test_lock();
    let volume_id = test_volume_id("vanished-root-drive-left");
    let provider = FakeVolumeProvider::shared();
    provider.mount("/Volumes/cmdr-vanished-root-test", DRIVE);
    let _installed = install_for_test(Arc::clone(&provider) as Arc<dyn VolumeProvider>);
    let tree = Indexed::new(
        |root| IndexPathSpace::mount_rooted(native_text(root).into_owned()),
        VolumeWork::for_test_on(&volume_id, DRIVE),
    );
    cmdr_fs::dir_read::remove_dir_all(tree.path("projects")).unwrap();
    provider.mark_unmounted("/Volumes/cmdr-vanished-root-test");
    tree.rescan("projects/doomed/deps");

    assert!(tree.holds("projects/doomed/deps/pkg/index.js"));
    assert!(tree.holds("projects/kept/a.txt"));
    tree.writer.shutdown();
}

/// A renamed volume leaves nothing at its old root, which says nothing about its files.
#[test]
fn a_volume_whose_root_is_gone_keeps_every_row() {
    let volume_id = test_volume_id("vanished-root-renamed");
    let tree = Indexed::new(
        |root| IndexPathSpace::mount_rooted(native_text(root).into_owned()),
        VolumeWork::for_test(&volume_id),
    );
    let elsewhere = non_excluded_tempdir();
    std::fs::rename(tree.base.path(), elsewhere.path().join("renamed")).unwrap();
    tree.rescan("projects/doomed/deps");

    assert!(tree.holds("projects/doomed/deps/pkg/index.js"));
    tree.writer.shutdown();
}

/// ❗ "You may not look" is not "it's gone", for the folder itself and for one above it.
#[cfg(unix)]
#[test]
fn a_folder_cmdr_may_not_read_keeps_every_row() {
    use std::os::unix::fs::PermissionsExt;
    let set_mode = |path: &Path, mode| std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    for locked in ["projects/doomed/deps", "projects/doomed", "projects"] {
        let tree = Indexed::on_the_boot_disk();
        set_mode(&tree.path(locked), 0o000);
        tree.rescan("projects/doomed/deps");
        set_mode(&tree.path(locked), 0o755);
        assert!(
            tree.holds("projects/doomed/deps/pkg/index.js"),
            "{locked} was only locked"
        );
        tree.writer.shutdown();
    }
}

/// A folder that can be entered but not listed can't confirm that a child is gone.
#[cfg(unix)]
#[test]
fn a_parent_that_will_not_list_confirms_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let set_mode = |path: &Path, mode| std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    let tree = Indexed::on_the_boot_disk();
    cmdr_fs::dir_read::remove_dir_all(tree.path("projects/doomed")).unwrap();
    set_mode(&tree.path("projects"), 0o311);
    tree.rescan("projects/doomed/deps");
    set_mode(&tree.path("projects"), 0o755);

    assert!(tree.holds("projects/doomed"), "nobody saw the parent without it");
    tree.writer.shutdown();
}
