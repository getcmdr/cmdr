//! What the in-flight ledger vocabulary records, what it refuses to record, and
//! what `CopyTransaction` undoes when it isn't committed.

use super::super::reversal::reverse_copy_transaction;
use super::*;
use cmdr_fs::testing::TestDir;
use std::fs;

/// Creates a temporary test directory with a unique name.
fn create_temp_dir(name: &str) -> TestDir {
    TestDir::new(&format!("write_test_{}", name))
}

/// A local file is snapshotted with both halves of its identity, and the size is
/// the file's own.
#[test]
fn a_local_file_records_its_size_and_node() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("photo.raw");
    fs::write(&file, b"0123456789").unwrap();

    let recorded = WrittenFile::local(file.clone());

    assert_eq!(recorded.path, file);
    let WrittenIdentity::LocalFile { size, node } = recorded.identity else {
        panic!("a local file must record a local-file identity, got {recorded:?}");
    };
    assert_eq!(size, 10);
    assert_eq!(node, WrittenIdentity::at_local_path(&file).node().unwrap());
}

/// The point of carrying the node id: a file swapped for a DIFFERENT file of
/// exactly the same size is a different entry, which size alone can't see. This
/// is what an editor's write-temp-then-rename does to a destination.
#[test]
fn a_same_size_replacement_is_a_different_identity() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("notes.txt");
    fs::write(&file, b"before").unwrap();
    let recorded = WrittenFile::local(file.clone());

    // Replace it the way an editor does: write a temp, rename it over the top.
    let temp = tmp.path().join("notes.txt.tmp");
    fs::write(&temp, b"after!").unwrap();
    fs::rename(&temp, &file).unwrap();

    let now = WrittenIdentity::at_local_path(&file);
    assert_eq!(
        now.recorded_size(),
        recorded.identity.recorded_size(),
        "the replacement is the same size, so size alone can't tell them apart"
    );
    assert_ne!(now, recorded.identity, "the node id has to tell them apart");
}

/// A directory records its node and no size: a directory's reported size shifts
/// as children come and go, so recording it would report a folder as changed for
/// nothing more than a file dropped into it.
#[test]
fn a_local_directory_records_its_node_and_no_size() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("album");
    fs::create_dir(&dir).unwrap();

    let recorded = WrittenFile::local(dir);

    assert!(
        matches!(recorded.identity, WrittenIdentity::LocalDir { .. }),
        "got {:?}",
        recorded.identity
    );
    assert_eq!(recorded.identity.recorded_size(), None);
}

/// A symlink describes ITSELF. `symlink_metadata` reads the link's own node, so a
/// copied link is recognizable even when it dangles.
#[test]
fn a_symlink_records_the_link_not_its_target() {
    // A link needs Developer Mode or elevation on Windows.
    if cmdr_fs::testing::skip_without_symlinks() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let target = tmp.path().join("target.bin");
    fs::write(&target, vec![0u8; 4096]).unwrap();
    let link = tmp.path().join("link");
    cmdr_fs::testing::symlink(&target, &link).unwrap();

    let recorded = WrittenFile::local(link.clone());

    assert_ne!(
        recorded.identity,
        WrittenFile::local(target).identity,
        "the link must not borrow its target's identity"
    );
    assert_eq!(recorded.identity, WrittenIdentity::at_local_path(&link));
}

/// A path that can't be stat'd is unprovable, and says so.
#[test]
fn a_missing_path_is_unverifiable() {
    let tmp = tempfile::tempdir().unwrap();

    let recorded = WrittenFile::local(tmp.path().join("never-existed"));

    assert_eq!(recorded.identity, WrittenIdentity::Unverifiable);
    assert_eq!(recorded.identity.recorded_size(), None);
}

/// A volume file carries the size the write reported, and no node: no backend
/// but the local filesystem has one.
#[test]
fn a_volume_file_records_its_size_only() {
    let recorded = WrittenFile::volume(PathBuf::from("/share/clip.mov"), 1_048_576);

    assert_eq!(recorded.identity, WrittenIdentity::VolumeFile { size: 1_048_576 });
    assert_eq!(recorded.identity.recorded_size(), Some(1_048_576));
}

// ── The local copy's ledger (`CopyTransaction`) ──

#[test]
fn copy_transaction_rollback_deletes_files_and_dirs_in_reverse() {
    // Build a real on-disk transaction: nested dirs + a file, then roll
    // back. Both removals must happen. The rollback must walk dirs in
    // reverse-creation order so the leaf is removed before its parent.
    let tmp = tempfile::tempdir().unwrap();
    let outer = tmp.path().join("outer");
    let inner = outer.join("inner");
    fs::create_dir(&outer).unwrap();
    fs::create_dir(&inner).unwrap();
    let file = inner.join("data.bin");
    fs::write(&file, b"hello").unwrap();

    let mut tx = CopyTransaction::new();
    tx.record_dir(outer.clone());
    tx.record_dir(inner.clone());
    tx.record_file(WrittenFile::local(file.clone()));

    reverse_copy_transaction(&mut tx);

    assert!(!file.exists(), "file must be removed on rollback");
    assert!(!inner.exists(), "inner dir must be removed (leaf-first)");
    assert!(!outer.exists(), "outer dir must be removed");
}

#[test]
fn copy_transaction_commit_prevents_drop_rollback() {
    // Kills: replace CopyTransaction::commit with (), and the `!self.committed`
    // guard in Drop. After commit(), files must survive Drop.
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("kept.txt");
    fs::write(&file, b"persist").unwrap();

    {
        let mut tx = CopyTransaction::new();
        tx.record_file(WrittenFile::local(file.clone()));
        tx.commit();
    } // Drop runs here.

    assert!(file.exists(), "commit() must prevent the Drop-based rollback");
}

#[test]
fn copy_transaction_drop_rolls_back_when_not_committed() {
    // Kills: replace <impl Drop>::drop with (), and `delete !` in Drop.
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("ephemeral.txt");
    fs::write(&file, b"will be gone").unwrap();

    {
        let mut tx = CopyTransaction::new();
        tx.record_file(WrittenFile::local(file.clone()));
        // No commit; Drop should roll back.
    }

    assert!(!file.exists(), "Drop-on-uncommitted must remove recorded files");
}

#[test]
fn copy_transaction_record_methods_push_in_order() {
    // Kills: replace record_file/record_dir with ().
    let mut tx = CopyTransaction::new();
    tx.record_file(WrittenFile::local(PathBuf::from("/a")));
    tx.record_file(WrittenFile::local(PathBuf::from("/b")));
    tx.record_dir(PathBuf::from("/d1"));
    assert_eq!(tx.created_file_paths(), vec![PathBuf::from("/a"), PathBuf::from("/b")]);
    assert_eq!(tx.created_dirs, vec![PathBuf::from("/d1")]);
    tx.commit(); // suppress Drop rollback (paths don't exist anyway, but be tidy)
}

#[test]
fn copy_transaction_pops_the_newest_file_first() {
    // The ledger is a stack: a reversal takes the newest entry off as it undoes
    // it, so what's left is exactly what this operation still has on disk.
    let mut tx = CopyTransaction::new();
    tx.record_file(WrittenFile::local(PathBuf::from("/a")));
    tx.record_file(WrittenFile::local(PathBuf::from("/b")));

    assert_eq!(tx.pop_file().map(|f| f.path), Some(PathBuf::from("/b")));
    assert_eq!(tx.created_file_paths(), vec![PathBuf::from("/a")]);
    assert_eq!(tx.pop_file().map(|f| f.path), Some(PathBuf::from("/a")));
    assert!(tx.pop_file().is_none(), "an emptied ledger claims nothing");
    tx.commit();
}

/// ❗ The panic net removes only what this operation made. A file saved over, or swapped for another,
/// since it landed is the person's by then, and so is one nobody could look at when it landed.
#[test]
fn the_panic_net_keeps_a_file_that_changed_since_it_landed() {
    let tmp = tempfile::tempdir().unwrap();
    let [untouched, saved, swapped, unknown] =
        ["untouched.txt", "saved.txt", "swapped.txt", "unknown.txt"].map(|name| tmp.path().join(name));
    let mut tx = CopyTransaction::new();
    for file in [&untouched, &saved, &swapped] {
        fs::write(file, b"as copied").unwrap();
        tx.record_file(WrittenFile::local(file.clone()));
    }
    tx.record_file(WrittenFile::local_stat(unknown.clone(), None));
    fs::write(&unknown, b"anything").unwrap();
    fs::write(&saved, b"saved over in place").unwrap();
    let editors = tmp.path().join("editors.tmp");
    fs::write(&editors, b"as edited").unwrap();
    fs::rename(&editors, &swapped).unwrap();

    drop(tx);

    assert!(!untouched.exists(), "the copy's own file goes");
    assert_eq!(fs::read(&saved).unwrap(), b"saved over in place");
    assert_eq!(fs::read(&swapped).unwrap(), b"as edited", "the same size, another file");
    assert!(unknown.exists(), "nothing proves whose it is");
}

/// ❗ An edit in place can keep the size and the node, so the date has to answer too.
#[test]
fn the_panic_net_keeps_a_file_edited_in_place_at_the_same_size() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("edited.txt");
    fs::write(&file, b"as copied").unwrap();
    let mut tx = CopyTransaction::new();
    tx.record_file(WrittenFile::local_stat(
        file.clone(),
        fs::symlink_metadata(&file).ok().as_ref(),
    ));
    fs::write(&file, b"as edited").unwrap();
    let later = SystemTime::now() + std::time::Duration::from_secs(5);
    fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(later)
        .unwrap();

    drop(tx);

    assert_eq!(fs::read(&file).unwrap(), b"as edited");
}

/// A rollback over an entry that is already gone completes rather than panicking.
///
/// An external delete between the record and the reversal (the user, another
/// tool, a racing sweep) is ordinary, and a `CopyTransaction` that panicked on
/// one would take the reversal down for every OTHER entry behind it.
#[test]
fn copy_transaction_rollback_tolerates_an_already_deleted_file() {
    let temp_dir = create_temp_dir("rollback_missing");
    let file = temp_dir.join("file1.txt");
    fs::write(&file, "content1").unwrap();

    let mut tx = CopyTransaction::new();
    tx.record_file(WrittenFile::local(file.clone()));

    // Somebody else got there first.
    fs::remove_file(&file).unwrap();

    reverse_copy_transaction(&mut tx);
}

/// The panic net removes what this operation made even when the copy carried
/// Locked or a `deny delete` ACL onto it.
#[cfg(target_os = "macos")]
#[test]
fn the_panic_net_removes_a_locked_or_deny_delete_copy() {
    use cmdr_fs::testing::metadata_fixture::{MetadataFixture, add_deny_delete_acl};

    let fixture = MetadataFixture::new("ledger_blocked");
    let dir = fixture.join("folder");
    fs::create_dir(&dir).unwrap();
    let locked = fixture.locked_file("folder/locked.txt");
    let acl = fixture.deny_delete_file("folder/acl.txt");
    add_deny_delete_acl(&dir);

    {
        let mut tx = CopyTransaction::new();
        tx.record_dir(dir.clone());
        tx.record_file(WrittenFile::local(locked.clone()));
        tx.record_file(WrittenFile::local(acl.clone()));
        // No commit; Drop rolls back.
    }

    assert!(!locked.exists() && !acl.exists(), "both copies are gone");
    assert!(!dir.exists(), "and so is the folder they were made in");
}

/// A `._` file that came into a folder the copy made is somebody else's, like any newcomer.
#[test]
fn the_panic_net_keeps_a_folder_somebody_put_a_dotted_file_into() {
    let tmp = create_temp_dir("net-dotted");
    let dir = tmp.join("made");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("._theirs"), b"the only copy").unwrap();

    let mut tx = CopyTransaction::new();
    tx.record_dir(dir.clone());
    drop(tx);

    assert_eq!(fs::read(dir.join("._theirs")).unwrap(), b"the only copy");
}
