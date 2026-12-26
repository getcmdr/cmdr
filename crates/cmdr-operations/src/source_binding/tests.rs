//! What the binding must notice, and what it must leave alone.
//!
//! Every case here is a way a reviewed source can stop being the source that was
//! reviewed. The engine's own suites cover what happens to the survivors; these
//! cover which sources survive at all, driven through the same
//! `retain_bound_sources*` entry points the four starters call.

use cmdr_fs::app_path::AppPathBuf;
use std::path::{Path, PathBuf};

use super::{
    CheckEnded, ExpectedSources, LocalContent, RemoteContent, SourceFingerprint, normalized_path, retain_bound_sources,
    retain_bound_sources_on, retain_bound_sources_with_sizes,
};
use crate::event_sinks::CollectorEventSink;
use crate::state::WriteOperationState;
use crate::testing::TestOperations;
use crate::types::{SourceItemOutcome, WriteOperationType};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operation_log::types::SkipReason;

/// A scratch file, as the start hands it to its bodies.
fn write_file(dir: &Path, name: &str, contents: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, contents).expect("write fixture file");
    as_started(&path)
}

/// A test's path as a caller binds it: the app path the start takes.
fn key(path: &Path) -> AppPathBuf {
    crate::testing::app_path_of(path)
}

/// A test's path as a start hands it to its `std::path` bodies: its app path
/// ([`key`]), crossed as the start crosses it, the spelling the binding's keys meet.
fn as_started(path: &Path) -> PathBuf {
    crate::testing::start_native_of(&key(path))
}

fn expect_current(paths: &[PathBuf]) -> ExpectedSources {
    ExpectedSources::new(paths.iter().map(|path| {
        (
            key(path),
            SourceFingerprint::capture_local(path).expect("fixture is stat-able"),
        )
    }))
}

/// Drives the real local entry point, so every case here exercises what the
/// starters exercise.
fn retain(
    expected: &ExpectedSources,
    sink: &CollectorEventSink,
    sources: &[PathBuf],
) -> Result<Vec<PathBuf>, CheckEnded> {
    retain_bound_sources(
        sink,
        "op",
        WriteOperationType::Delete,
        &unqueued(),
        Some(expected),
        sources.to_vec(),
    )
}

/// An operation that never waited in the queue, so only the binding decides, on an
/// engine of its own.
fn unqueued() -> WriteOperationState {
    TestOperations::new().new_operation_state(std::time::Duration::ZERO)
}

fn skipped_paths(sink: &CollectorEventSink) -> Vec<String> {
    sink.source_items_done
        .lock_ignore_poison()
        .iter()
        .filter(|event| event.outcome == SourceItemOutcome::Skipped)
        .map(|event| event.source_path.clone())
        .collect()
}

async fn seed_remote(volume: &dyn Volume, path: &Path, contents: &[u8]) {
    if volume.exists(&crate::testing::app_path_of(path)).await {
        volume
            .delete(&crate::testing::app_path_of(path))
            .await
            .expect("clear the previous entry");
    }
    volume
        .create_file(&crate::testing::app_path_of(path), contents)
        .await
        .expect("seed remote entry");
}

#[test]
fn an_unchanged_source_survives_and_says_nothing() {
    let dir = TestDir::new("binding_unchanged");
    let file = write_file(&dir, "report.pdf", b"one");
    let expected = expect_current(std::slice::from_ref(&file));
    let sink = CollectorEventSink::new();

    let kept = retain(&expected, &sink, std::slice::from_ref(&file));

    assert_eq!(kept, Ok(vec![file]), "the source is exactly what was reviewed");
    assert!(
        sink.source_items_done.lock_ignore_poison().is_empty(),
        "a source that passed is reported by the operation that runs it, not by the pre-flight"
    );
}

/// An operation nobody bound runs untouched. This is the property that keeps the
/// pre-flight from being a second execution path: for every user-started copy,
/// move, delete, and trash it is a no-op.
#[test]
fn an_unbound_operation_keeps_every_source_and_emits_nothing() {
    let dir = TestDir::new("binding_absent");
    let file = write_file(&dir, "report.pdf", b"one");
    // A source that would fail any binding: it does not exist at all.
    let ghost = dir.join("never-existed.pdf");
    let sink = CollectorEventSink::new();

    let kept = retain_bound_sources(
        &sink,
        "op",
        WriteOperationType::Delete,
        &unqueued(),
        None,
        vec![file.clone(), ghost.clone()],
    );

    assert_eq!(kept, Ok(vec![file, ghost]));
    assert!(sink.source_items_done.lock_ignore_poison().is_empty());
    assert!(sink.complete.lock_ignore_poison().is_empty());
}

#[test]
fn a_source_rewritten_since_review_is_dropped_and_reported() {
    let dir = TestDir::new("binding_rewritten");
    let file = write_file(&dir, "report.pdf", b"one");
    let expected = expect_current(std::slice::from_ref(&file));

    // Same name, same inode, different bytes: exactly the case a name-only check
    // waves through.
    write_file(&dir, "report.pdf", b"a different document entirely");

    let sink = CollectorEventSink::new();
    let kept = retain(&expected, &sink, std::slice::from_ref(&file));

    assert_eq!(
        kept,
        Err(CheckEnded::NothingLeft),
        "the reviewed bytes are gone, so the source is not ours"
    );
    assert_eq!(skipped_paths(&sink), vec![crate::wire_paths::engine_text(&file)]);
    assert!(
        !sink.source_items_done.lock_ignore_poison()[0].source_removed,
        "it changed, it didn't vanish, so no snapshot may drop its row"
    );
}

#[test]
fn a_source_replaced_by_a_different_file_of_the_same_size_is_dropped() {
    let dir = TestDir::new("binding_swapped");
    let file = write_file(&dir, "invoice.pdf", b"aaaa");
    let expected = expect_current(std::slice::from_ref(&file));

    // A swap that preserves size, and at mtime granularity could preserve that
    // too. The inode is what still tells them apart.
    std::fs::remove_file(&file).expect("remove original");
    write_file(&dir, "invoice.pdf", b"bbbb");

    let sink = CollectorEventSink::new();
    let kept = retain(&expected, &sink, std::slice::from_ref(&file));

    assert_eq!(
        kept,
        Err(CheckEnded::NothingLeft),
        "a new inode under the old name is a different file"
    );
    assert_eq!(skipped_paths(&sink), vec![crate::wire_paths::engine_text(&file)]);
}

#[test]
fn a_source_that_vanished_is_dropped_and_reported_as_removed() {
    let dir = TestDir::new("binding_vanished");
    let file = write_file(&dir, "temp.log", b"one");
    let expected = expect_current(std::slice::from_ref(&file));
    std::fs::remove_file(&file).expect("remove");

    let sink = CollectorEventSink::new();
    let kept = retain(&expected, &sink, std::slice::from_ref(&file));

    assert_eq!(kept, Err(CheckEnded::NothingLeft));
    assert!(
        sink.source_items_done.lock_ignore_poison()[0].source_removed,
        "the file really is gone, so every stale search snapshot may drop it"
    );
}

/// ❗ "Gone" and "changed" are two different things to hear, and a folder that left is known to be
/// one, since the binding knows what was reviewed.
#[test]
fn what_left_and_what_changed_each_say_so_and_keep_their_kind() {
    let dir = TestDir::new("binding_gone_or_changed");
    let changed = write_file(&dir, "report.pdf", b"one");
    let kept = write_file(&dir, "kept.pdf", b"kept");
    let folder = dir.join("folder");
    std::fs::create_dir(&folder).expect("mkdir");
    let sources = [changed, folder.clone(), kept.clone()];
    let expected = expect_current(&sources);
    write_file(&dir, "report.pdf", b"a different document");
    std::fs::remove_dir(&folder).expect("rmdir");

    let (sink, state) = (CollectorEventSink::new(), unqueued());
    let left = retain_bound_sources(
        &sink,
        "op",
        WriteOperationType::Copy,
        &state,
        Some(&expected),
        sources.to_vec(),
    );

    assert_eq!(left, Ok(vec![kept]));
    let said = state.endings.completion("op", WriteOperationType::Copy);
    let reasons: Vec<_> = said.skip_reasons.iter().map(|r| (r.reason, r.count)).collect();
    assert_eq!(reasons, [(SkipReason::Drift, 1), (SkipReason::SourceGone, 1)]);
    let top = said.top_level_skipped.expect("a tally");
    assert_eq!((top.files, top.folders, top.kind_unknown), (1, 1, 0));
    let per_source: Vec<_> = sink
        .source_items_done
        .lock_ignore_poison()
        .iter()
        .map(|event| event.skip_reason)
        .collect();
    assert_eq!(per_source, [Some(SkipReason::Drift), Some(SkipReason::SourceGone)]);
}

/// An operation the binding emptied is OVER, and it did not fail: every source
/// already went out as a `Skipped` item, and a failure dialog on top of that would
/// be the engine editorializing about a decision the person may make differently.
#[test]
fn an_operation_the_binding_emptied_completes_rather_than_failing() {
    let dir = TestDir::new("binding_emptied");
    let file = write_file(&dir, "report.pdf", b"one");
    let expected = expect_current(std::slice::from_ref(&file));
    write_file(&dir, "report.pdf", b"changed");

    let sink = CollectorEventSink::new();
    assert_eq!(
        retain(&expected, &sink, std::slice::from_ref(&file)),
        Err(CheckEnded::NothingLeft)
    );

    let complete = sink.complete.lock_ignore_poison();
    assert_eq!(complete.len(), 1, "the operation announces its own end");
    assert_eq!((complete[0].files_processed, complete[0].files_skipped), (1, 1));
    let reasons: Vec<_> = complete[0].skip_reasons.iter().map(|r| (r.reason, r.count)).collect();
    assert_eq!(reasons, [(SkipReason::Drift, 1)], "it changed");
    assert_eq!(complete[0].bytes_processed, 0);
    assert!(sink.errors.lock_ignore_poison().is_empty(), "nothing failed");
}

/// ❗ A cancelled operation says so, even one the binding also emptied: "done" would tell an agent
/// its cancel came too late.
#[tokio::test]
async fn a_cancelled_operation_the_binding_emptied_says_cancelled() {
    let dir = TestDir::new("binding_emptied_cancelled");
    let file = write_file(&dir, "report.pdf", b"one");
    let expected = expect_current(std::slice::from_ref(&file));
    write_file(&dir, "report.pdf", b"changed");
    let engine = TestOperations::new();
    let op = engine.register("op-bound-stopped");
    engine.cancel_write_operation(op.id(), false);
    let volume = InMemoryVolume::new("binding-stopped");
    let (id, kind, sources) = (op.id().as_str(), WriteOperationType::Move, vec![file.clone()]);

    for form in ["local", "with sizes", "volume"] {
        let sink = CollectorEventSink::new();
        let ended = match form {
            "local" => retain_bound_sources(&sink, id, kind, op.state(), Some(&expected), sources.clone()).err(),
            "with sizes" => {
                retain_bound_sources_with_sizes(&sink, id, kind, op.state(), Some(&expected), sources.clone(), None)
                    .err()
            }
            _ => retain_bound_sources_on(&volume, &sink, id, kind, op.state(), Some(&expected), vec![key(&file)])
                .await
                .err(),
        };

        assert_eq!(ended, Some(CheckEnded::Cancelled), "{form}: nothing is left to do");
        assert_eq!(sink.cancelled.lock_ignore_poison().len(), 1, "{form}: one cancel");
        assert!(sink.complete.lock_ignore_poison().is_empty(), "{form}: ❌ never done");
    }
}

/// The reason a directory can't be bound to its own size and mtime: those move
/// with every child write, so a proposal to delete a build directory would be
/// refused the moment anything built.
#[test]
fn a_directory_whose_children_changed_is_still_the_same_directory() {
    let dir = TestDir::new("binding_dir");
    let target = as_started(&dir.join("target"));
    std::fs::create_dir(&target).expect("create dir");
    std::fs::write(target.join("a.o"), b"one").expect("seed child");
    let expected = expect_current(std::slice::from_ref(&target));

    std::fs::write(target.join("b.o"), b"two").expect("add a child");
    std::fs::remove_file(target.join("a.o")).expect("remove a child");

    let sink = CollectorEventSink::new();
    let kept = retain(&expected, &sink, std::slice::from_ref(&target));

    assert_eq!(
        kept,
        Ok(vec![target]),
        "the folder the user picked is still that folder"
    );
}

#[test]
fn a_directory_that_became_a_file_is_dropped() {
    let dir = TestDir::new("binding_dir_to_file");
    let target = as_started(&dir.join("notes"));
    std::fs::create_dir(&target).expect("create dir");
    let expected = expect_current(std::slice::from_ref(&target));

    std::fs::remove_dir(&target).expect("remove dir");
    std::fs::write(&target, b"now a file").expect("write a file in its place");

    let sink = CollectorEventSink::new();
    let kept = retain(&expected, &sink, std::slice::from_ref(&target));

    assert_eq!(
        kept,
        Err(CheckEnded::NothingLeft),
        "a file where a folder was is not the reviewed source"
    );
}

/// Binding is all-or-nothing: a caller that names only some of its sources has a
/// bug, and acting on the unnamed ones would be acting on something nobody
/// reviewed.
#[test]
fn a_source_the_binding_does_not_name_is_dropped_rather_than_waved_through() {
    let dir = TestDir::new("binding_partial");
    let named = write_file(&dir, "named.txt", b"one");
    let unnamed = write_file(&dir, "unnamed.txt", b"two");
    let expected = expect_current(std::slice::from_ref(&named));

    let sink = CollectorEventSink::new();
    let kept = retain(&expected, &sink, &[named.clone(), unnamed.clone()]);

    assert_eq!(kept, Ok(vec![named]));
    assert_eq!(skipped_paths(&sink), vec![crate::wire_paths::engine_text(&unnamed)]);
}

#[test]
fn the_survivors_keep_the_callers_order() {
    let dir = TestDir::new("binding_order");
    let first = write_file(&dir, "1.txt", b"one");
    let stale = write_file(&dir, "2.txt", b"two");
    let third = write_file(&dir, "3.txt", b"three");
    let expected = expect_current(&[first.clone(), stale.clone(), third.clone()]);
    write_file(&dir, "2.txt", b"changed");

    let sink = CollectorEventSink::new();
    let kept = retain(&expected, &sink, &[first.clone(), stale, third.clone()]);

    assert_eq!(kept, Ok(vec![first, third]));
}

/// Trash reports bytes from a list indexed by position. Filtering the sources
/// without the sizes would credit every later item with its predecessor's bytes,
/// which is a progress bar that lies for the whole operation.
#[test]
fn a_dropped_source_takes_its_size_with_it() {
    let dir = TestDir::new("binding_sizes");
    let first = write_file(&dir, "1.txt", b"a");
    let stale = write_file(&dir, "2.txt", b"bb");
    let third = write_file(&dir, "3.txt", b"ccc");
    let expected = expect_current(&[first.clone(), stale.clone(), third.clone()]);
    write_file(&dir, "2.txt", b"changed");

    let sink = CollectorEventSink::new();
    let kept = retain_bound_sources_with_sizes(
        &sink,
        "op",
        WriteOperationType::Trash,
        &unqueued(),
        Some(&expected),
        vec![first.clone(), stale, third.clone()],
        Some(vec![1, 2, 3]),
    );

    assert_eq!(kept, Ok((vec![first, third], Some(vec![1, 3]))));
}

#[tokio::test]
async fn a_remote_source_rewritten_since_review_is_dropped_and_reported() {
    let volume = InMemoryVolume::new("Share");
    let path = PathBuf::from("/photos/holiday.jpg");
    seed_remote(&volume, &path, b"original").await;
    let expected = ExpectedSources::new([(
        key(&path),
        SourceFingerprint::capture_remote(&volume, &key(&path))
            .await
            .expect("capture remote"),
    )]);

    seed_remote(&volume, &path, b"replaced with something longer").await;

    let sink = CollectorEventSink::new();
    let kept = retain_bound_sources_on(
        &volume,
        &sink,
        "op",
        WriteOperationType::Delete,
        &unqueued(),
        Some(&expected),
        vec![crate::testing::app_path_of(&path)],
    )
    .await;

    assert_eq!(kept, Err(CheckEnded::NothingLeft));
    assert_eq!(skipped_paths(&sink), vec![crate::wire_paths::engine_text(&path)]);
    assert!(
        !sink.source_items_done.lock_ignore_poison()[0].source_removed,
        "it changed on the share; it is still there"
    );
}

#[tokio::test]
async fn an_unchanged_remote_source_survives() {
    let volume = InMemoryVolume::new("Share");
    let path = PathBuf::from("/photos/holiday.jpg");
    seed_remote(&volume, &path, b"original").await;
    let expected = ExpectedSources::new([(
        key(&path),
        SourceFingerprint::capture_remote(&volume, &key(&path))
            .await
            .expect("capture remote"),
    )]);

    let sink = CollectorEventSink::new();
    let kept = retain_bound_sources_on(
        &volume,
        &sink,
        "op",
        WriteOperationType::Delete,
        &unqueued(),
        Some(&expected),
        vec![crate::testing::app_path_of(&path)],
    )
    .await;

    assert_eq!(kept, Ok(vec![crate::testing::app_path_of(&path)]));
    assert!(sink.source_items_done.lock_ignore_poison().is_empty());
}

#[tokio::test]
async fn a_remote_source_that_vanished_is_reported_as_removed() {
    let volume = InMemoryVolume::new("Share");
    let path = PathBuf::from("/photos/holiday.jpg");
    seed_remote(&volume, &path, b"original").await;
    let expected = ExpectedSources::new([(
        key(&path),
        SourceFingerprint::capture_remote(&volume, &key(&path))
            .await
            .expect("capture remote"),
    )]);
    volume
        .delete(&crate::testing::app_path_of(&path))
        .await
        .expect("delete remote file");

    let sink = CollectorEventSink::new();
    let kept = retain_bound_sources_on(
        &volume,
        &sink,
        "op",
        WriteOperationType::Delete,
        &unqueued(),
        Some(&expected),
        vec![crate::testing::app_path_of(&path)],
    )
    .await;

    assert_eq!(kept, Err(CheckEnded::NothingLeft));
    assert!(sink.source_items_done.lock_ignore_poison()[0].source_removed);
}

/// Honouring a `Local` expectation on a volume route is not the same as trusting
/// it. A path that only exists in the volume’s namespace cannot be stat’d locally,
/// so the expectation goes unsettled and the source is dropped rather than guessed at.
#[tokio::test]
async fn a_local_expectation_for_a_path_only_the_volume_has_is_dropped() {
    let volume = InMemoryVolume::new("Share");
    let path = PathBuf::from("/photos/holiday.jpg");
    seed_remote(&volume, &path, b"original").await;
    let expected = ExpectedSources::new([(
        key(&path),
        SourceFingerprint::Local {
            id: Some(cmdr_fs::file_identity::FileId::from_stored(1, 2)),
            content: LocalContent::File {
                size: 8,
                modified_nanos: None,
            },
        },
    )]);

    let sink = CollectorEventSink::new();
    let kept = retain_bound_sources_on(
        &volume,
        &sink,
        "op",
        WriteOperationType::Delete,
        &unqueued(),
        Some(&expected),
        vec![crate::testing::app_path_of(&path)],
    )
    .await;

    assert_eq!(kept, Err(CheckEnded::NothingLeft));
}

/// The journal's mtime column is Unix SECONDS, and undo compares it against
/// `FileEntry::modified_at`, also Unix seconds. A local fingerprint holds
/// NANOseconds, so recording it raw would make every undo report drift and refuse,
/// silently disabling undo.
#[test]
fn a_local_fingerprint_journals_its_mtime_in_whole_seconds() {
    let fingerprint = SourceFingerprint::Local {
        id: Some(cmdr_fs::file_identity::FileId::from_stored(1, 2)),
        content: LocalContent::File {
            size: 4096,
            // Truncated, not rounded: `Duration::as_secs` on the read side floors
            // too, so the two readings of one file agree exactly.
            modified_nanos: Some(1_700_000_000_987_654_321),
        },
    };
    assert_eq!(fingerprint.journal_snapshot(), (Some(4096), Some(1_700_000_000)));
}

/// The unit-agreement test: one real file, read through both sides of the
/// contract. This is what a wrong conversion breaks, and asserting `is_some()`
/// alone would not catch it.
#[test]
fn a_journaled_mtime_equals_the_live_reading_undo_rechecks_it_against() {
    let dir = TestDir::new("binding_snapshot_unit");
    let source = write_file(&dir, "receipt.pdf", b"reviewed");
    let fingerprint = SourceFingerprint::capture_local(&source).expect("capture");

    let (size, mtime) = fingerprint.journal_snapshot();
    let live = cmdr_local::reading::get_single_entry(&source, cmdr_fs::volume::host::VolumeHost::detached().listings())
        .expect("read the live entry");

    assert_eq!(mtime, live.modified_at.map(|secs| secs as i64));
    assert_eq!(size, live.size.map(|size| size as i64));
    assert!(mtime.is_some(), "a local file must journal a verifiable mtime");
}

/// A remote fingerprint already holds `FileEntry::modified_at`, so it needs no
/// conversion — and must not get one.
#[test]
fn a_remote_fingerprint_journals_the_seconds_it_already_holds() {
    let fingerprint = SourceFingerprint::Remote {
        normalized_path: "/photos/holiday.jpg".to_string(),
        content: RemoteContent::File {
            size: Some(4096),
            modified: Some(1_700_000_000),
        },
    };
    assert_eq!(fingerprint.journal_snapshot(), (Some(4096), Some(1_700_000_000)));
}

/// A backend that reports no mtime (MTP, some SMB servers) journals none, so the
/// recheck falls back to size alone rather than inventing a value that would read
/// as a match.
#[test]
fn a_remote_fingerprint_with_no_mtime_journals_none() {
    let fingerprint = SourceFingerprint::Remote {
        normalized_path: "/share/receipt.pdf".to_string(),
        content: RemoteContent::File {
            size: Some(1_024),
            modified: None,
        },
    };
    assert_eq!(fingerprint.journal_snapshot(), (Some(1_024), None));
}

/// A directory has no bytes of its own to be held to, so undo falls back to its
/// other checks rather than reading a size that means nothing.
#[test]
fn a_directory_journals_no_size_and_no_mtime() {
    let fingerprint = SourceFingerprint::Local {
        id: Some(cmdr_fs::file_identity::FileId::from_stored(1, 2)),
        content: LocalContent::Directory,
    };
    assert_eq!(fingerprint.journal_snapshot(), (None, None));
}

/// A caller fingerprints once, when the suggestion is made, and cannot know which
/// route the operation takes weeks later: `copy_between_volumes` hands a both-local
/// transfer to the local starters and everything else to the Volume engine. So a
/// `Local` expectation has to be honoured on the volume route too, or a bound
/// local-to-MTP copy would skip every source it was handed.
#[tokio::test]
async fn a_local_expectation_is_honoured_on_a_volume_route() {
    let dir = TestDir::new("binding_dispatch_local");
    let file = write_file(&dir, "report.pdf", b"as reviewed");
    let expected = expect_current(std::slice::from_ref(&file));
    let volume = InMemoryVolume::new("Share");
    let sink = CollectorEventSink::new();
    let kept = retain_bound_sources_on(
        &volume,
        &sink,
        "op",
        WriteOperationType::Copy,
        &unqueued(),
        Some(&expected),
        vec![crate::testing::app_path_of(&file)],
    )
    .await;
    assert_eq!(
        kept,
        Ok(vec![crate::testing::app_path_of(&file)]),
        "the local identity still settles it"
    );
    assert!(sink.source_items_done.lock_ignore_poison().is_empty());
}

/// The other half of that dispatch: honouring a `Local` expectation on a volume
/// route must not mean waving it through. A local file that changed is still
/// dropped, with the volume sitting right there unasked.
#[tokio::test]
async fn a_changed_local_source_is_dropped_on_a_volume_route_too() {
    let dir = TestDir::new("binding_dispatch_changed");
    let file = write_file(&dir, "report.pdf", b"as reviewed");
    let expected = expect_current(std::slice::from_ref(&file));
    write_file(&dir, "report.pdf", b"edited since the approval");
    let volume = InMemoryVolume::new("Share");
    let sink = CollectorEventSink::new();
    let kept = retain_bound_sources_on(
        &volume,
        &sink,
        "op",
        WriteOperationType::Copy,
        &unqueued(),
        Some(&expected),
        vec![crate::testing::app_path_of(&file)],
    )
    .await;
    assert_eq!(kept, Err(CheckEnded::NothingLeft));
    assert_eq!(skipped_paths(&sink), vec![crate::wire_paths::engine_text(&file)]);
}

/// The reverse direction fails closed: a `Remote` identity needs the backend that
/// owns it, and the local starters have no volume to ask. Guessing would mean
/// running an operation nobody could verify.
#[test]
fn a_remote_expectation_cannot_be_settled_without_a_volume() {
    let dir = TestDir::new("binding_dispatch_remote_sync");
    let file = write_file(&dir, "report.pdf", b"as reviewed");
    let expected = ExpectedSources::new([(
        key(&file),
        SourceFingerprint::Remote {
            normalized_path: normalized_path(&key(&file)),
            content: RemoteContent::File {
                size: Some(11),
                modified: None,
            },
        },
    )]);
    let sink = CollectorEventSink::new();
    let kept = retain(&expected, &sink, std::slice::from_ref(&file));
    assert_eq!(
        kept,
        Err(CheckEnded::NothingLeft),
        "unverifiable is not the same as fine"
    );
    assert_eq!(skipped_paths(&sink), vec![crate::wire_paths::engine_text(&file)]);
}
