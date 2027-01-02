//! What a reversal acts on, what it refuses to touch, and how it reports the
//! difference.

use super::*;
use cmdr_fs::entry::VersionTag;
use cmdr_fs::os_error::OsErrorClass;
use std::fs;
use std::path::PathBuf;

/// The everyday case: nothing touched the file since the copy wrote it, so the
/// reversal removes it.
#[test]
fn a_file_still_as_the_copy_wrote_it_is_removed() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("photo.raw");
    fs::write(&file, b"0123456789").unwrap();
    let recorded = WrittenFile::local(file.clone());

    let result = remove_local_file(&recorded, &mut LastTry::default(), &OnDisk);

    assert!(matches!(result, ItemResult::Reversed));
    assert!(!file.exists());
}

/// The trap size alone can't see: an editor saving via write-temp-then-rename
/// leaves a DIFFERENT file of exactly the same length at the same path. The node
/// id catches it, and the reversal leaves the user's file alone.
#[test]
fn a_same_size_replacement_is_left_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("notes.txt");
    fs::write(&file, b"before").unwrap();
    let recorded = WrittenFile::local(file.clone());

    let incoming = tmp.path().join("notes.incoming");
    fs::write(&incoming, b"after!").unwrap();
    fs::rename(&incoming, &file).unwrap();

    let result = remove_local_file(&recorded, &mut LastTry::default(), &OnDisk);

    assert!(matches!(result, ItemResult::Skipped(SkipReason::Drift)));
    assert!(file.exists(), "somebody else's file must survive");
}

/// A file appended to in place keeps its node id, so the size half of the check
/// is what catches it.
#[test]
fn a_file_edited_in_place_is_left_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("log.txt");
    fs::write(&file, b"one line\n").unwrap();
    let recorded = WrittenFile::local(file.clone());
    fs::write(&file, b"one line\nand another\n").unwrap();

    assert!(matches!(
        remove_local_file(&recorded, &mut LastTry::default(), &OnDisk),
        ItemResult::Skipped(SkipReason::Drift)
    ));
    assert!(file.exists());
}

/// Somebody already removed it. The end state the reversal wanted holds, so this
/// counts as undone rather than as something to tell the user about.
#[test]
fn a_file_already_gone_counts_as_done_rather_than_a_skip() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("gone.txt");
    fs::write(&file, b"here for now").unwrap();
    let recorded = WrittenFile::local(file.clone());
    fs::remove_file(&file).unwrap();

    let mut tally = ReversalTally::<PathBuf>::default();
    tally.record(
        remove_local_file(&recorded, &mut LastTry::default(), &OnDisk),
        file.clone(),
    );
    let report = tally.into_cancel_rollback();

    assert_eq!(report.reversed, 1, "the desired end state already held");
    assert!(report.skips.is_empty(), "and there's nothing to report about it");
    assert_eq!(report.outcome, CancelRollbackOutcome::RolledBack);
}

/// An entry whose stat failed when the ledger recorded it is unprovable, and an
/// unprovable file is one a reversal fails safe on. ❌ Not to be confused with a
/// partial, which has no identity for a very different reason.
#[test]
fn an_entry_with_no_identity_is_left_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("mystery.bin");
    fs::write(&file, b"whose is this?").unwrap();
    let recorded = WrittenFile::local_stat(file.clone(), None);

    let result = remove_local_file(&recorded, &mut LastTry::default(), &OnDisk);

    assert!(matches!(
        result,
        ItemResult::Skipped(SkipReason::UnverifiablePrecondition)
    ));
    assert!(file.exists());
}

/// The recheck stats the way the ledger recorded: a copied symlink whose target
/// doesn't exist has to be FOUND and removed, not read as already gone and left
/// dangling at the destination.
#[cfg(unix)]
#[test]
fn a_copied_symlink_that_dangles_is_still_recognized() {
    let tmp = tempfile::tempdir().unwrap();
    let link = tmp.path().join("shortcut");
    cmdr_fs::testing::symlink(tmp.path().join("nothing-here"), &link).unwrap();
    let recorded = WrittenFile::local(link.clone());

    assert_eq!(recheck_local(&recorded), Recheck::Act);
    assert!(matches!(
        remove_local_file(&recorded, &mut LastTry::default(), &OnDisk),
        ItemResult::Reversed
    ));
}

/// A directory this copy created that somebody has since put a file into stays,
/// and says why.
#[test]
fn a_created_directory_someone_put_a_file_into_stays() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("album");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("theirs.txt"), b"mine now").unwrap();

    assert!(matches!(
        remove_local_dir_if_empty(&dir, &OnDisk),
        ItemResult::Skipped(SkipReason::DirNotEmpty)
    ));
    assert!(dir.exists());

    fs::remove_file(dir.join("theirs.txt")).unwrap();
    assert!(matches!(remove_local_dir_if_empty(&dir, &OnDisk), ItemResult::Reversed));
    assert!(!dir.exists());
}

/// What a backend's stat says of a file of `size`.
fn stat_of(size: Option<u64>, modified_at: Option<u64>, version: Option<VersionTag>) -> FileEntry {
    FileEntry {
        size,
        modified_at,
        version,
        ..FileEntry::test_row("report.pdf", "/share/report.pdf", false, false)
    }
}

/// A file the backend said nothing of but its size once it landed is known by that alone.
#[test]
fn a_volume_file_the_backend_now_reports_at_another_size_is_left_alone() {
    let recorded = WrittenFile::volume(PathBuf::from("/share/report.pdf"), 4096);

    assert_eq!(
        recheck_volume(&recorded, &stat_of(Some(4096), Some(7), None)),
        PresentRecheck::Act
    );
    assert_eq!(
        recheck_volume(&recorded, &stat_of(Some(9000), Some(7), None)),
        PresentRecheck::Skip(SkipReason::Drift),
        "a different size is a different file"
    );
    assert_eq!(
        recheck_volume(&recorded, &stat_of(None, Some(7), None)),
        PresentRecheck::Skip(SkipReason::UnverifiablePrecondition),
        "a backend that won't say fails safe"
    );
}

/// ❗ A save of the same size shows in the date or in the version, so what the backend told of
/// either once the file landed has to be told again.
#[test]
fn a_volume_file_saved_again_at_its_size_is_left_alone() {
    let tag = |text| VersionTag::of_etag(text);
    let mut recorded =
        WrittenFile::volume(PathBuf::from("/share/report.pdf"), 10).landed_at(LandedModified::Known(Some(7)));
    recorded.landed_version = tag("one");
    let (drift, unproven) = (
        PresentRecheck::Skip(SkipReason::Drift),
        PresentRecheck::Skip(SkipReason::UnverifiablePrecondition),
    );
    for (modified_at, version, expected) in [
        (Some(7), tag("one"), PresentRecheck::Act),
        (Some(8), tag("one"), drift),
        (Some(7), tag("two"), drift),
        (None, tag("one"), unproven),
        (Some(7), None, unproven),
    ] {
        assert_eq!(
            recheck_volume(&recorded, &stat_of(Some(10), modified_at, version)),
            expected,
            "{modified_at:?} {version:?}"
        );
    }
}

/// ❗ A FAT drive behind a server keeps even seconds alone, and its OS can show the odd one it was given
/// until it reads the drive again. That's the copy all the same, and only a second DOWN to an even one is.
#[test]
fn a_date_the_drive_rounded_after_the_landing_is_still_the_copys() {
    let landed =
        |at| WrittenFile::volume(PathBuf::from("/share/report.pdf"), 10).landed_at(LandedModified::Known(Some(at)));
    let drift = PresentRecheck::Skip(SkipReason::Drift);
    for (landed_at, now, expected) in [
        (1_700_000_001, 1_700_000_000, PresentRecheck::Act),
        (1_700_000_001, 1_700_000_002, drift),
        (1_700_000_002, 1_700_000_001, drift),
        (1_700_000_002, 1_700_000_000, drift),
    ] {
        assert_eq!(
            recheck_volume(&landed(landed_at), &stat_of(Some(10), Some(now), None)),
            expected,
            "landed at {landed_at}, now {now}"
        );
    }
}

/// The three outcomes a cancel can report, and the boundary between them.
#[test]
fn the_reported_outcome_follows_what_the_reversal_managed() {
    let path = PathBuf::from("/a/one.txt");

    let empty = ReversalTally::<PathBuf>::default().into_cancel_rollback();
    assert_eq!(
        empty.outcome,
        CancelRollbackOutcome::RolledBack,
        "an empty ledger is vacuously fully reversed"
    );

    let mut full = ReversalTally::<PathBuf>::default();
    full.record(ItemResult::Reversed, path.clone());
    assert_eq!(full.into_cancel_rollback().outcome, CancelRollbackOutcome::RolledBack);

    let mut with_a_skip = ReversalTally::<PathBuf>::default();
    with_a_skip.record(ItemResult::Reversed, path.clone());
    with_a_skip.record(ItemResult::Skipped(SkipReason::Drift), path.clone());
    let report = with_a_skip.into_cancel_rollback();
    assert_eq!(report.outcome, CancelRollbackOutcome::PartiallyRolledBack);
    assert_eq!(report.reversed, 1);
    assert_eq!(report.skips.len(), 1);
    assert_eq!(report.skips[0].count, 1);
    assert_eq!(report.skips[0].example_name, "one.txt");

    let mut stopped_at_once = ReversalTally::<PathBuf>::default();
    stopped_at_once.mark_canceled();
    assert_eq!(
        stopped_at_once.into_cancel_rollback().outcome,
        CancelRollbackOutcome::NotRolledBack,
        "a reversal stopped before it reached an item undid nothing"
    );

    let mut stopped_partway = ReversalTally::<PathBuf>::default();
    stopped_partway.record(ItemResult::Reversed, path.clone());
    stopped_partway.mark_canceled();
    assert_eq!(
        stopped_partway.into_cancel_rollback().outcome,
        CancelRollbackOutcome::PartiallyRolledBack
    );
}

/// A copy that carried Locked or a `deny delete` ACL onto what it landed made
/// something `unlink` refuses, even for its owner. The reversal clears both on
/// the item it verified, then removes it, so Cancel and roll back can always
/// undo the copy.
#[cfg(target_os = "macos")]
#[test]
fn a_locked_or_deny_delete_copy_is_cleared_and_removed() {
    use cmdr_fs::testing::metadata_fixture::{MetadataFixture, add_deny_delete_acl};

    let fixture = MetadataFixture::new("reversal_blocked");
    let locked = fixture.locked_file("locked.txt");
    let acl = fixture.deny_delete_file("acl.txt");
    let dir = fixture.join("folder");
    fs::create_dir(&dir).unwrap();
    add_deny_delete_acl(&dir);

    for file in [&locked, &acl] {
        let recorded = WrittenFile::local(file.clone());
        assert!(
            matches!(
                remove_local_file(&recorded, &mut LastTry::default(), &OnDisk),
                ItemResult::Reversed
            ),
            "{}",
            file.display()
        );
        assert!(!file.exists());
    }
    assert!(matches!(remove_local_dir_if_empty(&dir, &OnDisk), ItemResult::Reversed));
    assert!(!dir.exists());
}

/// Windows' sharing and lock violations are "in use", like `EBUSY`.
#[cfg(windows)]
#[test]
fn a_sharing_violation_is_in_use() {
    for code in [32, 33, 170] {
        assert_eq!(refusal_reason(&io::Error::from_raw_os_error(code)), SkipReason::InUse);
    }
}

/// An open handle that shares nothing keeps a real removal out on Windows; the file goes
/// once it closes.
#[cfg(windows)]
#[test]
fn a_file_another_app_has_open_is_in_use_until_it_closes() {
    use std::os::windows::fs::OpenOptionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("open.txt");
    fs::write(&path, b"copied").unwrap();
    let recorded = WrittenFile::local(path.clone());

    let holder = fs::OpenOptions::new().read(true).share_mode(1).open(&path).unwrap();
    assert!(matches!(
        remove_local_file(&recorded, &mut LastTry::default(), &OnDisk),
        ItemResult::Skipped(SkipReason::InUse)
    ));
    assert!(path.exists());

    drop(holder);
    assert!(matches!(
        remove_local_file(&recorded, &mut LastTry::default(), &OnDisk),
        ItemResult::Reversed
    ));
}

#[test]
fn only_a_held_item_reads_as_in_use() {
    let busy = OsErrorClass::Busy.host_code().unwrap();
    assert_eq!(refusal_reason(&io::Error::from_raw_os_error(busy)), SkipReason::InUse);
    assert_eq!(
        refusal_reason(&io::ErrorKind::PermissionDenied.into()),
        SkipReason::Failed
    );
}

/// One that arrives after the look: the removal itself refuses, `._` files included, and says why.
#[test]
fn a_dotted_file_that_arrives_after_the_look_keeps_its_folder() {
    struct Late;
    impl Removals for Late {
        fn file(&self, path: &Path) -> Result<(), RemovalRefusal> {
            OnDisk.file(path)
        }
        fn dir(&self, path: &Path) -> Result<(), RemovalRefusal> {
            fs::write(path.join("._late"), b"the only copy").unwrap();
            OnDisk.dir(path)
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("album");
    fs::create_dir(&dir).unwrap();

    let result = remove_local_dir_if_empty(&dir, &Late);

    assert!(
        matches!(result, ItemResult::Skipped(SkipReason::DirNotEmpty)),
        "{result:?}"
    );
    assert!(dir.join("._late").exists());
}
