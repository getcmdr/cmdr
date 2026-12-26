//! What the trash does with one item and with a batch: where an item lands, the
//! refusal a batch reports, and the terminal event each ending emits.
//!
//! A `#[path]` child of `trash.rs`, so `super::` here is `trash`.

use super::*;
use crate::testing::TestOperations;
#[cfg(target_os = "macos")]
use crate::testing::TrashCleanup;
use crate::types::CancelRollbackOutcome;
use cmdr_fs::testing::TestDir;
use std::fs;
use std::sync::Arc;
use std::time::Duration;

#[cfg(target_os = "macos")]
fn create_test_dir(name: &str) -> TestDir {
    TestDir::new(&format!("trash_test_{}", name))
}

// ========================================================================
// move_to_trash_sync tests
// ========================================================================

#[cfg(target_os = "macos")]
#[test]
fn test_move_to_trash_sync_file() {
    let tmp = create_test_dir("trash_sync_file");
    let file = tmp.join("test.txt");
    fs::write(&file, "content").unwrap();
    assert!(fs::symlink_metadata(&file).is_ok());
    let _trash = TrashCleanup::of(&[&file]);

    let result = move_to_trash_sync(&file);
    assert!(result.is_ok());
    assert!(fs::symlink_metadata(&file).is_err());

    // The in-trash location (resultingItemURL) is captured and points into
    // the user's Trash — the rollback restore depends on this dest.
    let in_trash = result.unwrap().expect("macOS reports an in-trash location");
    assert!(
        in_trash.components().any(|c| c.as_os_str() == ".Trash"),
        "expected a ~/.Trash path, got {}",
        in_trash.display()
    );
    assert!(fs::symlink_metadata(&in_trash).is_ok(), "the item exists in Trash");
}

// ========================================================================
// trash_dir_for_path tests
// ========================================================================

/// The resolver has to agree with where the trash move actually puts things,
/// or "Go to trash" navigates somewhere the item isn't. Trashing a real file
/// and comparing its recorded location against the resolver is the only check
/// that pins the two together.
#[cfg(target_os = "macos")]
#[test]
fn trash_dir_for_path_matches_where_the_item_actually_landed() {
    let tmp = create_test_dir("trash_dir_resolve");
    let file = tmp.join("test.txt");
    fs::write(&file, "content").unwrap();
    let _trash = TrashCleanup::of(&[&file]);

    let resolved = trash_dir_for_path(&file).expect("the boot volume has a trash");
    let in_trash = move_to_trash_sync(&file)
        .expect("trash succeeds")
        .expect("macOS reports an in-trash location");

    assert_eq!(
        in_trash.parent(),
        Some(resolved.as_path()),
        "resolver said {}, the item landed in {}",
        resolved.display(),
        in_trash.display()
    );
}

/// The case the feature exists for: by the time anyone asks where a trashed item
/// went, its original path is gone. Cocoa refuses to resolve a volume for a path
/// that doesn't exist, so the ancestor walk is what keeps the answer coming.
#[cfg(target_os = "macos")]
#[test]
fn trash_dir_for_path_answers_for_a_path_that_is_already_gone() {
    let tmp = create_test_dir("trash_dir_missing");
    let never_existed = tmp.join("no-such-file.txt");

    let resolved = trash_dir_for_path(&never_existed).expect("the volume still has a trash");
    assert!(
        resolved.components().any(|c| c.as_os_str() == ".Trash"),
        "expected a ~/.Trash path, got {}",
        resolved.display()
    );
}

/// A whole subtree can be gone, not only the leaf (trashing a folder takes its
/// children with it), so the walk must climb as far as it needs to.
#[cfg(target_os = "macos")]
#[test]
fn trash_dir_for_path_climbs_past_several_missing_levels() {
    let tmp = create_test_dir("trash_dir_deep_missing");
    let deep = tmp.join("gone").join("also-gone").join("file.txt");

    assert!(
        trash_dir_for_path(&deep).is_some(),
        "a path several levels below a live ancestor still resolves"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn test_move_to_trash_sync_directory() {
    let tmp = create_test_dir("trash_sync_dir");
    let dir = tmp.join("subdir");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("inner.txt"), "data").unwrap();
    let _trash = TrashCleanup::of(&[&dir]);

    let result = move_to_trash_sync(&dir);
    assert!(result.is_ok());
    assert!(fs::symlink_metadata(&dir).is_err());
}

#[test]
fn test_move_to_trash_sync_nonexistent() {
    let result = move_to_trash_sync(Path::new("/nonexistent_12345/file.txt"));
    assert!(result.is_err());
    assert!(matches!(result.unwrap_err(), MutationError::NotFound { .. }));
}

#[cfg(target_os = "macos")]
#[test]
fn test_move_to_trash_sync_dangling_symlink() {
    let tmp = create_test_dir("trash_sync_dangling");
    let target = tmp.join("target.txt");
    let link = tmp.join("link.txt");
    fs::write(&target, "data").unwrap();
    cmdr_fs::testing::symlink(&target, &link).unwrap();
    // Remove the target, leaving a dangling symlink
    fs::remove_file(&target).unwrap();

    // The link itself still exists (symlink_metadata succeeds)
    assert!(fs::symlink_metadata(&link).is_ok());
    // But path.exists() would return false (follows symlink)
    assert!(!link.exists());
    let _trash = TrashCleanup::of(&[&link]);

    // move_to_trash_sync should handle this correctly
    let result = move_to_trash_sync(&link);
    assert!(result.is_ok());
    assert!(fs::symlink_metadata(&link).is_err());
}

// ========================================================================
// trash_files_with_progress tests (via CollectorEventSink)
// ========================================================================

use crate::event_sinks::CollectorEventSink;

/// Empty source list short-circuits: no destructive work, but a
/// `write-complete` event still fires so the FE dialog closes cleanly.
#[test]
fn trash_empty_sources_emits_complete_via_sink() {
    let events = Arc::new(CollectorEventSink::new());
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::from_millis(0)));

    let result = trash_files_with_progress(&*events, "op-trash-empty", &state, &[], None, FinderFallback::Off);
    assert!(result.is_ok(), "expected Ok, got {:?}", result);

    let complete = events.complete.lock().unwrap();
    assert_eq!(complete.len(), 1);
    assert_eq!(complete[0].files_processed, 0);
    assert_eq!(complete[0].bytes_processed, 0);
    assert!(events.cancelled.lock().unwrap().is_empty());
    assert!(events.errors.lock().unwrap().is_empty());
}

/// Pre-cancel: `Stopped` set before the loop's first iteration. Trash
/// emits `write-cancelled` via the sink and returns
/// `WriteOperationError::Cancelled` without invoking `move_to_trash_sync`.
/// Source path is intentionally bogus — the cancel check fires first, so
/// the path is never stat'd.
#[test]
fn trash_pre_cancel_emits_cancelled_via_sink() {
    let events = Arc::new(CollectorEventSink::new());
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::from_millis(0)));
    state.intent().set_for_test(crate::OperationIntent::Stopped); // Stopped

    let sources = [PathBuf::from("/nonexistent_trash_test_12345/file.txt")];
    let result = trash_files_with_progress(&*events, "op-trash-cancel", &state, &sources, None, FinderFallback::Off);
    assert!(matches!(result, Err(WriteOperationError::Cancelled { .. })));

    let cancelled = events.cancelled.lock().unwrap();
    assert_eq!(cancelled.len(), 1);
    assert_eq!(cancelled[0].files_processed, 0);
    assert_eq!(cancelled[0].rollback.outcome, CancelRollbackOutcome::NotRolledBack);
    assert!(events.complete.lock().unwrap().is_empty());
}

/// All sources missing: trash emits `write-error` via the sink and
/// returns `IoError`. Tests the all-failed branch without invoking
/// `move_to_trash_sync` (the missing-source branch short-circuits
/// before the trash call).
#[test]
fn trash_all_sources_missing_emits_error_via_sink() {
    let events = Arc::new(CollectorEventSink::new());
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::from_millis(0)));

    let sources = [
        PathBuf::from("/nonexistent_trash_test_aaa/x.txt"),
        PathBuf::from("/nonexistent_trash_test_bbb/y.txt"),
    ];
    let result = trash_files_with_progress(
        &*events,
        "op-trash-all-missing",
        &state,
        &sources,
        None,
        FinderFallback::Off,
    );
    // Vanished sources, so `Other`: the dialog must not offer a permission grant
    // as the way through something that isn't a permission problem.
    assert!(matches!(
        result,
        Err(WriteOperationError::TrashRefused {
            item_count: 2,
            reason: TrashRefusalKind::Other,
            ..
        })
    ));

    let errors = events.errors.lock().unwrap();
    assert_eq!(errors.len(), 1);
    assert!(events.complete.lock().unwrap().is_empty());
}

/// One item failing leaves the rest of the batch running, so the operation's
/// own terminal event says nothing about that item. Before this, it said
/// nothing at all: a caller tracking per-source outcomes waited forever for a
/// verdict on a file that was never going to move.
#[test]
fn a_source_trash_could_not_take_reports_itself_as_failed() {
    let events = Arc::new(CollectorEventSink::new());
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::from_millis(0)));
    let missing = PathBuf::from("/nonexistent_trash_test_ccc/gone.txt");

    let result = trash_files_with_progress(
        &*events,
        "op-trash-one-missing",
        &state,
        std::slice::from_ref(&missing),
        None,
        FinderFallback::Off,
    );
    assert!(matches!(
        result,
        Err(WriteOperationError::TrashRefused {
            item_count: 1,
            reason: TrashRefusalKind::Other,
            ..
        })
    ));

    let items = events.source_items_done.lock().unwrap();
    assert_eq!(items.len(), 1, "the item that couldn't be taken speaks for itself");
    assert_eq!(items[0].source_path, missing.display().to_string());
    assert_eq!(items[0].outcome, SourceItemOutcome::Failed);
    assert!(
        items[0].source_removed,
        "a NotFound source really is gone, so a stale search snapshot may drop it"
    );
}

/// Runs a batch of `names` through a trash that answers each as `answer` says, taking the item
/// away whenever it says it did.
fn trashed_through(
    names: &[&str],
    state: &Arc<WriteOperationState>,
    answer: impl Fn(&str) -> Result<TrashLanding, TrashRefusalKind>,
) -> (Arc<CollectorEventSink>, Result<(), WriteOperationError>) {
    let dir = TestDir::new("trash_through");
    let sources: Vec<PathBuf> = names.iter().map(|name| dir.join(name)).collect();
    for source in &sources {
        fs::write(source, "x").unwrap();
    }
    let to_trash = |source: &Path| {
        let name = source.file_name().unwrap().to_string_lossy();
        match answer(&name) {
            Ok(landing) => {
                fs::remove_file(source).unwrap();
                Ok(landing)
            }
            Err(reason) => Err(MutationError::TrashRefused {
                reason,
                detail: "no".into(),
                codes: None,
            }),
        }
    };
    let events = Arc::new(CollectorEventSink::new());
    let result = trash_files_through(
        &to_trash,
        &*events,
        "op-trash-through",
        state,
        &mut sources.iter(),
        None,
        FinderFallback::Off,
    );
    (events, result)
}

fn kept(reason: TrashRefusalKind, item_count: u32) -> TrashRefusedReason {
    TrashRefusedReason { reason, item_count }
}

/// A batch refused for several reasons says each one with its own count, whether some of it went
/// or none did.
#[test]
fn a_mixed_batch_keeps_every_reason_with_its_count() {
    let engine = TestOperations::new();
    let answer = |name: &str| match name.split('-').next().unwrap() {
        "fine" => Ok(TrashLanding::Unreported),
        "big" => Err(TrashRefusalKind::PastBinLimit),
        "held" => Err(TrashRefusalKind::InUse),
        _ => Err(TrashRefusalKind::BinRefused),
    };
    let expected = [
        kept(TrashRefusalKind::InUse, 1),
        kept(TrashRefusalKind::PastBinLimit, 2),
        kept(TrashRefusalKind::BinRefused, 1),
    ];

    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    let (events, result) = trashed_through(&["broken-1", "big-1", "fine-1", "held-1", "big-2"], &state, answer);
    result.expect("some of it went");
    let complete = events.complete.lock().unwrap();
    let refused = complete[0].refused.as_ref().expect("some of it stayed");
    assert_eq!((refused.item_count, refused.reason), (4, TrashRefusalKind::InUse));
    assert_eq!(refused.by_reason, expected);
    assert_eq!(complete[0].may_be_deleted, None);

    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    let (_, result) = trashed_through(&["broken-1", "big-1", "held-1", "big-2"], &state, answer);
    let Err(WriteOperationError::TrashRefused {
        item_count,
        reason,
        by_reason,
        ..
    }) = result
    else {
        panic!("nothing went: {result:?}");
    };
    assert_eq!((item_count, reason), (4, TrashRefusalKind::InUse));
    assert_eq!(by_reason, expected);
}

/// ❗ An item the OS says it took without a trace of it in the trash isn't refused and isn't an
/// ordinary delete: it's counted as gone, and named once, when the batch ends.
#[test]
fn an_item_that_may_be_deleted_for_good_is_named_and_not_refused() {
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    let names = ["fine", "lost-1", "lost-2", "lost-3", "lost-4", "lost-5", "lost-6"];

    let (events, result) = trashed_through(&names, &state, |name| {
        Ok(if name == "fine" {
            TrashLanding::At("/trash/fine".into())
        } else {
            TrashLanding::MayBeDeleted
        })
    });

    result.expect("every item is gone from its folder");
    let complete = events.complete.lock().unwrap();
    assert_eq!((complete[0].files_processed, &complete[0].refused), (7, &None));
    let items = complete[0].may_be_deleted.as_ref().expect("said once, at the end");
    assert_eq!(items.item_count, 6);
    let named: Vec<_> = items
        .paths
        .iter()
        .map(|path| path.rsplit('/').next().unwrap())
        .collect();
    assert_eq!(named, ["lost-1", "lost-2", "lost-3", "lost-4", "lost-5"]);
}

/// A stop before the batch is through still says it.
#[test]
fn a_stopped_batch_still_names_what_may_be_deleted_for_good() {
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    let stopped = Arc::clone(&state);

    let (events, result) = trashed_through(&["lost", "next"], &state, |_| {
        stopped.intent().set_for_test(crate::OperationIntent::Stopped);
        Ok(TrashLanding::MayBeDeleted)
    });

    assert!(matches!(result, Err(WriteOperationError::Cancelled { .. })));
    let cancelled = events.cancelled.lock().unwrap();
    let items = cancelled[0].rollback.may_be_deleted.as_ref().expect("said");
    assert_eq!(items.item_count, 1);
}

/// The mixed ending, which is the one that used to lie. Two items in, one taken,
/// one refused: the terminal event reported a plain success with `files_skipped: 0`
/// and said nothing at all about the item still sitting in the pane (David's
/// 2026-09-17 log, a Dropbox online-only file beside an ordinary one). So the
/// completion carries what stayed behind, with its typed reason.
#[cfg(target_os = "macos")]
#[test]
fn a_partly_refused_batch_reports_what_it_left_behind() {
    let events = Arc::new(CollectorEventSink::new());
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::from_millis(0)));
    let tmp = create_test_dir("trash_partial");
    let taken = tmp.join("taken.txt");
    fs::write(&taken, "content").unwrap();
    let refused = tmp.join("no-such-file.txt");
    let _trash = TrashCleanup::of(&[&taken]);

    let sources = [taken.clone(), refused.clone()];
    let result = trash_files_with_progress(
        &*events,
        "op-trash-partial",
        &state,
        &sources,
        None,
        FinderFallback::Off,
    );
    assert!(result.is_ok(), "the item that DID go must not be reported as a failure");

    let complete = events.complete.lock().unwrap();
    assert_eq!(complete.len(), 1);
    assert_eq!(
        complete[0].files_processed, 1,
        "only the item that actually went counts"
    );
    assert_eq!(complete[0].files_skipped, 0, "what the OS refused is in neither count");
    let header = state.endings.header(cmdr_operation_log::types::ExecutionStatus::Done);
    assert_eq!(
        (header.item_count, header.items_done),
        (Some(1), 1),
        "nor in the history"
    );
    assert_eq!(
        complete[0].refused,
        Some(TrashRefusedItems {
            item_count: 1,
            reason: TrashRefusalKind::Other,
            by_reason: vec![TrashRefusedReason {
                reason: TrashRefusalKind::Other,
                item_count: 1,
            }],
            finder_may_trash: Vec::new(),
        }),
        "a completion that says nothing here reads as a clean success"
    );

    // The pane's accounting stays right: one item gone, one exactly where it was.
    let items = events.source_items_done.lock().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].source_path, taken.display().to_string());
    assert_eq!(items[0].outcome, SourceItemOutcome::Done);
    assert_eq!(items[1].source_path, refused.display().to_string());
    assert_eq!(items[1].outcome, SourceItemOutcome::Failed);
}

/// The other half of the contract: a batch the OS took in full still reports a
/// plain success, so the FE has nothing extra to say about it.
#[cfg(target_os = "macos")]
#[test]
fn a_batch_the_os_took_in_full_reports_nothing_left_behind() {
    let events = Arc::new(CollectorEventSink::new());
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::from_millis(0)));
    let tmp = create_test_dir("trash_all_taken");
    let first = tmp.join("first.txt");
    let second = tmp.join("second.txt");
    fs::write(&first, "content").unwrap();
    fs::write(&second, "content").unwrap();
    let _trash = TrashCleanup::of(&[&first, &second]);

    let sources = [first, second];
    let result = trash_files_with_progress(
        &*events,
        "op-trash-all-taken",
        &state,
        &sources,
        None,
        FinderFallback::Off,
    );
    assert!(result.is_ok());

    let complete = events.complete.lock().unwrap();
    assert_eq!(complete.len(), 1);
    assert_eq!(complete[0].files_processed, 2);
    assert_eq!(complete[0].refused, None);
}

#[test]
fn test_trash_item_error_captures_path_and_message() {
    let error = TrashItemError {
        path: PathBuf::from("/some/file.txt"),
        message: "Permission denied".into(),
        reason: TrashRefusalKind::NotPermitted,
        codes: None,
        online_only: false,
    };
    assert_eq!(error.path.display().to_string(), "/some/file.txt");
    assert_eq!(error.message, "Permission denied");
    assert_eq!(error.reason, TrashRefusalKind::NotPermitted);
}

/// A refused batch's summary names each item's path marked in a log line, and reads as
/// `path: why; path: why` everywhere else.
#[test]
fn a_refused_batch_summary_marks_each_path() {
    use cmdr_fs::log_error::LogError;

    let item = |path: &str, message: &str| TrashItemError {
        // allowed-native-text: trash runs on the local `root` disk only, so its records are native paths
        path: PathBuf::from(path),
        message: message.into(),
        reason: TrashRefusalKind::NotPermitted,
        codes: None,
        online_only: false,
    };
    let errors = [
        item("Trips/Lake House/a.jpg", "Permission denied"),
        item("Trips/Lake House/b.jpg", "no longer exists"),
    ];
    let summary = refused_summary(&errors);
    assert_eq!(
        summary.to_string(),
        "Trips/Lake House/a.jpg: Permission denied; Trips/Lake House/b.jpg: no longer exists"
    );
    let logged = LogError(&summary).to_string();
    for path in ["Trips/Lake House/a.jpg", "Trips/Lake House/b.jpg"] {
        assert!(logged.contains(&LogPrivate::path(path).to_string()), "{logged:?}");
    }
}

/// A batch's codes are each distinct chain once, in the order the items met them, so 14 files
/// refused alike read as one chain (cmdr-reports#121), and a batch none of whose items had
/// codes says so with `None`, ❌ never an empty string.
#[test]
fn a_batch_carries_each_distinct_os_code_chain_once() {
    let item = |codes: Option<&str>| TrashItemError {
        path: PathBuf::from("/some/file.txt"),
        message: String::new().into(),
        reason: TrashRefusalKind::TrashNotWritable,
        codes: codes.map(str::to_string),
        online_only: false,
    };
    let denied = "NSCocoaErrorDomain 513 < NSOSStatusErrorDomain -5000";
    let unsupported = "NSCocoaErrorDomain 3328";

    assert_eq!(refused_codes(&[]), None);
    assert_eq!(refused_codes(&[item(None), item(None)]), None);
    assert_eq!(
        refused_codes(&[item(Some(denied)), item(None), item(Some(denied))]).as_deref(),
        Some(denied)
    );
    assert_eq!(
        refused_codes(&[item(Some(unsupported)), item(Some(denied)), item(Some(unsupported))]).as_deref(),
        Some("NSCocoaErrorDomain 3328; NSCocoaErrorDomain 513 < NSOSStatusErrorDomain -5000")
    );
}

/// What an unwritable Trash says about itself: the owner against our euid and the mode, which
/// tell the migration case (a Trash owned by an old account's uid) from a mode change, and
/// nothing that names anyone (cmdr-reports#121). macOS only: the one OS with a trash folder.
#[cfg(target_os = "macos")]
#[test]
fn an_unwritable_trash_folder_describes_its_owner_and_mode() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TestDir::new("trash_folder_facts");
    let trash = dir.join(".Trash");
    fs::create_dir(&trash).expect("a stand-in trash folder");
    fs::set_permissions(&trash, fs::Permissions::from_mode(0o500)).expect("close it");
    // SAFETY: `geteuid` takes no arguments, touches no memory of ours, and can't fail.
    let euid = unsafe { libc::geteuid() };

    let facts = platform::trash_folder_facts(&trash);
    fs::set_permissions(&trash, fs::Permissions::from_mode(0o700)).expect("reopen it");

    assert!(
        facts.starts_with(&format!(
            "kind=home owner_uid={euid} euid={euid} mode=500 symlink=false flags=0x"
        )),
        "{facts}"
    );
    assert!(!facts.contains("trash_folder_facts"), "no path in it: {facts}");
    assert_eq!(platform::trash_folder_facts(&dir.join("gone")), "unreadable (errno 2)");
}

/// A batch reports the reason that opens the most doors, not the most common one:
/// eight vanished files beside one permission refusal is still a batch where a
/// permission grant might be the answer.
#[test]
fn a_batch_reports_the_reason_that_offers_the_user_the_most() {
    let item = |reason| TrashItemError {
        path: PathBuf::from("/some/file.txt"),
        message: String::new().into(),
        reason,
        codes: None,
        online_only: false,
    };

    assert_eq!(strongest_refusal(&[]), TrashRefusalKind::Other);
    assert_eq!(
        strongest_refusal(&[item(TrashRefusalKind::Other), item(TrashRefusalKind::Other)]),
        TrashRefusalKind::Other
    );
    assert_eq!(
        strongest_refusal(&[item(TrashRefusalKind::Other), item(TrashRefusalKind::NoTrashForVolume)]),
        TrashRefusalKind::NoTrashForVolume
    );
    assert_eq!(
        strongest_refusal(&[
            item(TrashRefusalKind::Other),
            item(TrashRefusalKind::NoTrashForVolume),
            item(TrashRefusalKind::NotPermitted),
        ]),
        TrashRefusalKind::NotPermitted
    );
}

/// Sets or clears an item's Finder Locked flag (`uchg`) the way a user would.
#[cfg(target_os = "macos")]
fn set_locked(path: &Path, locked: bool) {
    let flag = if locked { "uchg" } else { "nouchg" };
    let done = std::process::Command::new("chflags").arg(flag).arg(path).status();
    assert!(done.is_ok_and(|status| status.success()), "chflags {flag}");
}

/// A Locked item refuses with the same 513 as any permission refusal, and the
/// "permission" advice was a dead end for it: a permanent delete is refused too.
/// Regression anchor: ERR-JQK62 (cmdr-reports#54).
#[cfg(target_os = "macos")]
#[test]
fn a_locked_item_refuses_as_locked() {
    let tmp = create_test_dir("trash_locked_item");
    let file = tmp.join("locked.pdf");
    fs::write(&file, "content").unwrap();
    set_locked(&file, true);

    let result = move_to_trash_sync(&file);
    set_locked(&file, false);

    assert!(
        matches!(
            result,
            Err(MutationError::TrashRefused {
                reason: TrashRefusalKind::Locked,
                ..
            })
        ),
        "expected a Locked refusal, got {result:?}"
    );
    assert!(file.exists(), "a refused item stays where it was");
}

/// Same 513 for an item whose folder takes no writes, which no permanent delete can
/// get past either, so it gets its own reason and advice.
#[cfg(target_os = "macos")]
#[test]
fn an_item_in_a_folder_that_takes_no_writes_refuses_as_folder_not_writable() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = create_test_dir("trash_folder_not_writable");
    let folder = tmp.join("read-only");
    fs::create_dir(&folder).unwrap();
    let file = folder.join("report.pdf");
    fs::write(&file, "content").unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();

    let result = move_to_trash_sync(&file);
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();

    assert!(
        matches!(
            result,
            Err(MutationError::TrashRefused {
                reason: TrashRefusalKind::FolderNotWritable,
                ..
            })
        ),
        "expected a FolderNotWritable refusal, got {result:?}"
    );
    assert!(file.exists(), "a refused item stays where it was");
}

/// The two refusals read from the item outrank only the reasons that offer less: a
/// plain permission refusal still wins, because it may be a grant away.
#[test]
fn a_batch_ranks_the_item_level_refusals_between_permission_and_no_trash() {
    let item = |reason| TrashItemError {
        path: PathBuf::from("/some/file.txt"),
        message: String::new().into(),
        reason,
        codes: None,
        online_only: false,
    };

    assert_eq!(
        strongest_refusal(&[
            item(TrashRefusalKind::NoTrashForVolume),
            item(TrashRefusalKind::FolderNotWritable)
        ]),
        TrashRefusalKind::FolderNotWritable
    );
    assert_eq!(
        strongest_refusal(&[
            item(TrashRefusalKind::FolderNotWritable),
            item(TrashRefusalKind::Locked)
        ]),
        TrashRefusalKind::Locked
    );
    assert_eq!(
        strongest_refusal(&[item(TrashRefusalKind::Locked), item(TrashRefusalKind::NotPermitted)]),
        TrashRefusalKind::NotPermitted
    );
    assert_eq!(
        strongest_refusal(&[
            item(TrashRefusalKind::NoTrashForVolume),
            item(TrashRefusalKind::TrashNotWritable),
            item(TrashRefusalKind::OwnedByAnotherUser),
        ]),
        TrashRefusalKind::OwnedByAnotherUser
    );
    assert_eq!(
        strongest_refusal(&[
            item(TrashRefusalKind::TrashNotWritable),
            item(TrashRefusalKind::FolderNotWritable)
        ]),
        TrashRefusalKind::FolderNotWritable
    );
    assert_eq!(
        strongest_refusal(&[
            item(TrashRefusalKind::NoTrashForVolume),
            item(TrashRefusalKind::TrashNotWritable)
        ]),
        TrashRefusalKind::TrashNotWritable
    );
    // A file another program holds open (Windows) names a fix too: close it there.
    assert_eq!(
        strongest_refusal(&[item(TrashRefusalKind::NoTrashForVolume), item(TrashRefusalKind::InUse)]),
        TrashRefusalKind::InUse
    );
    assert_eq!(
        strongest_refusal(&[item(TrashRefusalKind::InUse), item(TrashRefusalKind::TrashNotWritable)]),
        TrashRefusalKind::TrashNotWritable
    );
}

/// The refusal carries the `NSError` codes beside the OS's words, so a report can tell
/// refusals with the same sentence apart, and its text names them BEFORE the words, where a
/// report's `detail=` cap can't reach. Regression anchors: ERR-KKQHK (cmdr-reports#104), whose
/// bundle held only the sentence, and ERR-J3GAK (cmdr-reports#121), whose cap cut the codes.
#[cfg(target_os = "macos")]
#[test]
fn a_refusal_names_its_error_codes() {
    let tmp = create_test_dir("trash_refusal_codes");
    let file = tmp.join("locked.txt");
    fs::write(&file, "content").unwrap();
    set_locked(&file, true);

    let result = move_to_trash_sync(&file);
    set_locked(&file, false);

    let Err(refusal @ MutationError::TrashRefused { .. }) = result else {
        panic!("expected a refusal, got {result:?}");
    };
    let MutationError::TrashRefused { codes, detail, .. } = &refusal else {
        unreachable!("matched just above");
    };
    let codes = codes.as_deref().expect("macOS names the codes");
    assert!(codes.starts_with("NSCocoaErrorDomain 513"), "{codes}");
    assert!(
        !detail.contains("NSCocoaErrorDomain"),
        "the words stay the OS's alone: {detail}"
    );
    let text = refusal.to_string();
    assert!(text.find(codes) < text.find(detail.as_str()), "codes first: {text}");
}

/// A sticky folder (`/tmp`'s `+t`) refuses a move of an item someone else owns even
/// though the folder itself is writable (cmdr-reports#104's repro on macOS 27.0: a
/// root-owned file in `/private/tmp` refuses as 513).
#[test]
fn a_sticky_folder_keeps_only_what_someone_else_owns() {
    const STICKY_WRITABLE: u32 = 0o41777;
    let facts = |folder_mode, folder_owner, item_owner, us| StickyFacts {
        folder_mode,
        folder_owner,
        item_owner,
        us,
    };

    assert!(
        sticky_rule_refuses(facts(STICKY_WRITABLE, 0, 0, 501)),
        "root's file in /tmp"
    );
    assert!(
        !sticky_rule_refuses(facts(STICKY_WRITABLE, 0, 501, 501)),
        "our own file"
    );
    assert!(
        !sticky_rule_refuses(facts(STICKY_WRITABLE, 501, 0, 501)),
        "our own folder"
    );
    assert!(
        !sticky_rule_refuses(facts(STICKY_WRITABLE, 0, 0, 0)),
        "root may move anything"
    );
    assert!(
        !sticky_rule_refuses(facts(0o40777, 0, 0, 501)),
        "a folder that isn't sticky"
    );
}

#[test]
fn test_cancellation_flag_checked_by_state() {
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::from_millis(200)));

    assert!(!state.intent().is_cancelled());
    state.intent().set_for_test(crate::OperationIntent::Stopped);
    assert!(state.intent().is_cancelled());
}

/// "Ask Finder to delete" trashes exactly the items the cloud drive refused, and only
/// from a batch that hadn't asked Finder yet (cmdr-reports#164).
#[test]
fn finder_is_offered_only_the_cloud_drive_refusals_of_a_batch_that_did_not_ask_it() {
    let item = |path: PathBuf, reason| TrashItemError {
        path,
        message: String::new().into(),
        reason,
        codes: None,
        online_only: false,
    };
    let errors = [
        item(PathBuf::from("/cloud/a.txt"), TrashRefusalKind::CloudDriveRefused),
        item(PathBuf::from("/cloud/locked.txt"), TrashRefusalKind::Locked),
        item(PathBuf::from("/cloud/b.txt"), TrashRefusalKind::CloudDriveRefused),
    ];

    assert_eq!(
        finder_may_trash(&errors, FinderFallback::Off),
        vec!["/cloud/a.txt".to_string(), "/cloud/b.txt".to_string()]
    );
    assert!(
        finder_may_trash(&errors, FinderFallback::On).is_empty(),
        "Finder already answered"
    );
    assert_eq!(
        strongest_refusal(&[
            item(PathBuf::from("/x"), TrashRefusalKind::TrashNotWritable),
            item(PathBuf::from("/y"), TrashRefusalKind::CloudDriveRefused)
        ]),
        TrashRefusalKind::CloudDriveRefused,
        "the cloud drive's refusal names a way through the Trash check can't"
    );
}

/// macOS's first "control Finder" prompt waits on a person, so a batch's clock pauses
/// for it and the ETA doesn't charge those minutes to the trash (cmdr-reports#164).
#[test]
fn a_finder_prompt_pauses_the_batchs_human_wait_clock() {
    use super::platform::PersonWait as _;
    let events = CollectorEventSink::new();
    let engine = TestOperations::new();
    let state = engine.new_operation_state(Duration::from_millis(0));
    let person = BatchPersonWait {
        state: &state,
        events: &events,
    };

    person.set_waiting(true);
    let opened = crate::rt::now();
    assert!(
        state.human_wait.total_at(opened + Duration::from_secs(60)) >= Duration::from_secs(60),
        "an open prompt is counted as a person's time"
    );

    person.set_waiting(false);
    let closed = state.human_wait.total_at(crate::rt::now());
    assert_eq!(
        state.human_wait.total_at(crate::rt::now() + Duration::from_secs(60)),
        closed,
        "an answered prompt stops counting"
    );
}
