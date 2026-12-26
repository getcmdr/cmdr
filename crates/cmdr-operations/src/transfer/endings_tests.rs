//! What a finished local copy or move says about each item it left out (#2339, #2528): the reason
//! it had, per file, on the completion event, while a real clash beside it stays the one skip
//! without a reason. And what the history's header counts, for a run nobody registered for
//! progress.

use cmdr_operation_log::types::OperationId;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{FolderIds, TestDir, hide_links_under, skip_without_symlinks, symlink};
use cmdr_operation_log::types::{ExecutionStatus, SkipReason};

use super::conflict_responder_test_support::ConflictResponderSink;
use super::copy::copy_files_with_progress_inner;
use super::move_op::test_support::run_local_move_engine;
use crate::fat_on_linux_test_support::fat_on_linux;
use crate::host::{OperationEventSink, SinkDecorator};
use crate::state::{OperationIntent, WriteOperationState};
use crate::testing::TestOperations;
use crate::types::{ConflictResolution, SourceItemOutcome, WriteCompleteEvent, WriteOperationConfig};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Engine {
    Copy,
    Rename,
    Staged,
}

struct Rig {
    engine: TestOperations,
    src: TestDir,
    dst: TestDir,
}

impl Rig {
    fn new(label: &str) -> Self {
        Self {
            engine: TestOperations::new(),
            src: TestDir::new(&format!("{label}-src")),
            dst: TestDir::new(&format!("{label}-dst")),
        }
    }

    fn write(&self, rel: &str) -> PathBuf {
        write(&self.src, rel)
    }

    fn state(&self) -> Arc<WriteOperationState> {
        Arc::new(self.engine.new_operation_state(Duration::ZERO))
    }

    /// Runs `engine` over `sources`, answering every question with "Skip all".
    fn run(&self, engine: Engine, state: &Arc<WriteOperationState>, sources: &[PathBuf]) -> ConflictResponderSink {
        let events = ConflictResponderSink::new(state, ConflictResolution::Skip, true);
        let config = WriteOperationConfig {
            conflict_resolution: ConflictResolution::Skip,
            ..WriteOperationConfig::default()
        };
        match engine {
            Engine::Copy => copy_files_with_progress_inner(
                &events,
                &OperationId::from_wire("op"),
                state,
                sources,
                &self.dst,
                &config,
            ),
            Engine::Rename | Engine::Staged => run_local_move_engine(
                engine == Engine::Staged,
                &events,
                "op",
                state,
                sources,
                &self.dst,
                &config,
            ),
        }
        .expect("it finishes");
        events
    }
}

fn write(root: &Path, rel: &str) -> PathBuf {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("mk parents");
    std::fs::write(&path, b"data").expect("a file");
    path
}

fn completed(events: &ConflictResponderSink) -> WriteCompleteEvent {
    let complete = events.inner.complete.lock_ignore_poison();
    assert_eq!(complete.len(), 1, "one ending");
    complete[0].clone()
}

fn reasons(complete: &WriteCompleteEvent) -> Vec<(SkipReason, usize)> {
    complete.skip_reasons.iter().map(|c| (c.reason, c.count)).collect()
}

fn last_reason(events: &ConflictResponderSink, source: &Path) -> (SourceItemOutcome, Option<SkipReason>) {
    let source = crate::wire_paths::engine_text(source);
    let done = events.inner.source_items_done.lock_ignore_poison();
    let last = done
        .iter()
        .rfind(|event| event.source_path == source)
        .expect("a verdict");
    (last.outcome, last.skip_reason)
}

/// A file, and a folder with two files in it, whose names the destination refuses, beside a file
/// that's there already: three have the reason, and the clash has none.
#[test]
fn a_refused_name_is_the_reason_for_every_file_it_keeps_out() {
    // `:` names a stream on Windows, and a trailing period needs the exact spelling there.
    if cfg!(windows) {
        return;
    }
    for engine in [Engine::Copy, Engine::Staged] {
        let rig = Rig::new("endings-refused");
        let sources = [
            rig.write("a:b"),
            rig.write("dir./one.txt").parent().expect("the folder").to_path_buf(),
            rig.write("clash.txt"),
            rig.write("fine.txt"),
        ];
        rig.write("dir./two.txt");
        write(&rig.dst, "clash.txt");
        let state = rig.state();
        state.destination_names.resolve(fat_on_linux);

        let events = rig.run(engine, &state, &sources);

        let complete = completed(&events);
        assert_eq!((complete.files_processed, complete.files_skipped), (5, 4), "{engine:?}");
        assert_eq!(reasons(&complete), [(SkipReason::NameRefused, 3)], "{engine:?}");
        let refused = (SourceItemOutcome::Skipped, Some(SkipReason::NameRefused));
        assert_eq!(last_reason(&events, &sources[0]), refused, "{engine:?}");
        assert_eq!(last_reason(&events, &sources[1]), refused, "{engine:?}");
        assert_eq!(
            last_reason(&events, &sources[2]),
            (SourceItemOutcome::Skipped, None),
            "{engine:?}: a clash has no reason of its own"
        );
    }
}

/// A link back up its own path was never at the destination, inside a folder or picked itself.
#[test]
fn a_link_that_leads_back_up_is_its_own_reason() {
    if skip_without_symlinks() {
        return;
    }
    for engine in [Engine::Copy, Engine::Staged] {
        let rig = Rig::new("endings-loop");
        let album = rig.write("album/a.txt").parent().expect("album").to_path_buf();
        symlink("..", album.join("up")).expect("a link");
        write(&rig.dst, "album/a.txt");
        let _hidden = hide_links_under(&rig.src, FolderIds::Kept);

        let inside = completed(&rig.run(engine, &rig.state(), std::slice::from_ref(&album)));
        assert_eq!(inside.files_skipped, 2, "{engine:?}: the clash and the link");
        assert_eq!(reasons(&inside), [(SkipReason::LinkLoop, 1)], "{engine:?}");

        let picked = completed(&rig.run(engine, &rig.state(), &[album.join("up")]));
        assert_eq!(reasons(&picked), [(SkipReason::LinkLoop, 1)], "{engine:?}");
        let top = picked.top_level_skipped.expect("a tally");
        assert_eq!((top.files, top.folders), (0, 1), "{engine:?}: nothing of it landed");
    }
}

/// A stop says what landed, the skipped file beside it left out, and an undone one says nothing did.
#[test]
fn the_history_of_a_stopped_run_counts_what_landed_and_is_still_there() {
    for engine in [Engine::Copy, Engine::Rename] {
        for (rollback, landed) in [(false, 1), (true, 0)] {
            let rig = Rig::new("endings-stopped");
            let sources = ["a-clash.txt", "b.txt", "c-asked.txt", "d-never.txt"].map(|name| rig.write(name));
            write(&rig.dst, "a-clash.txt");
            write(&rig.dst, "c-asked.txt");
            let state = rig.state();
            // Skips the first clash, and stops at the second.
            let events = StopsAtTheSecondClash {
                answers: ConflictResponderSink::new(&state, ConflictResolution::Skip, false),
                state: Arc::clone(&state),
                seen: AtomicUsize::new(0),
                rollback,
            };
            let config = WriteOperationConfig {
                conflict_resolution: ConflictResolution::Stop,
                ..WriteOperationConfig::default()
            };
            let ended = match engine {
                Engine::Copy => copy_files_with_progress_inner(
                    &events,
                    &OperationId::from_wire("op"),
                    &state,
                    &sources,
                    &rig.dst,
                    &config,
                ),
                _ => run_local_move_engine(false, &events, "op", &state, &sources, &rig.dst, &config),
            };

            assert!(ended.is_err(), "{engine:?}");
            let header = state.endings.header(ExecutionStatus::Canceled);
            assert_eq!(
                (header.item_count, header.items_done),
                (Some(4), landed),
                "{engine:?}, rollback {rollback}"
            );
        }
    }
}

/// A stopped move never claims an item that was where it was asked to go already: "Moved 1 item, then
/// canceled" over a move that moved nothing. A finished one counts it.
#[test]
fn a_stopped_move_does_not_count_an_item_that_was_already_in_place() {
    for engine in [Engine::Rename, Engine::Staged] {
        for intent in [OperationIntent::Stopped, OperationIntent::RollingBack] {
            let mut rig = Rig::new("endings-in-place");
            if engine == Engine::Staged {
                // Through the dispatch, which is what drops the item: `run_local_move_engine`'s own
                // staged route skips it.
                rig.engine = TestOperations::with(|builder| builder.items_on_another_disk(|_| true));
            }
            let here = write(&rig.dst, "here.txt");
            let sources = [
                here.clone(),
                rig.write("a-clash.txt"),
                rig.write("b-asked.txt"),
                rig.write("c-never.txt"),
            ];
            write(&rig.dst, "a-clash.txt");
            write(&rig.dst, "b-asked.txt");
            let state = rig.state();
            let events = StopsAtTheSecondClash {
                answers: ConflictResponderSink::new(&state, ConflictResolution::Skip, false),
                state: Arc::clone(&state),
                seen: AtomicUsize::new(0),
                rollback: intent == OperationIntent::RollingBack,
            };
            let config = WriteOperationConfig {
                conflict_resolution: ConflictResolution::Stop,
                ..WriteOperationConfig::default()
            };
            let ended = run_local_move_engine(false, &events, "op", &state, &sources, &rig.dst, &config);

            assert!(ended.is_err(), "{engine:?}");
            // The staged move can still land the item after the question, before it looks up, and
            // that one still stands in its old place too.
            let landed = rig.dst.join("c-never.txt").exists();
            let moved = u64::from(landed && !rig.src.join("c-never.txt").exists());
            let header = state.endings.header(ExecutionStatus::Canceled);
            assert_eq!(
                (header.item_count, header.items_done),
                (Some(4), moved),
                "{engine:?}, {intent:?}"
            );

            let finished = rig.state();
            let complete = completed(&rig.run(Engine::Rename, &finished, &[here, rig.write("fine.txt")]));
            assert_eq!((complete.files_processed, complete.files_skipped), (2, 0), "{engine:?}");
            assert_eq!(
                finished.endings.header(ExecutionStatus::Done).items_done,
                2,
                "{engine:?}"
            );
        }
    }
}

/// Clicks Rollback as the last file lands, after the loop's last look and before the copy says it's done.
struct RollsBackAsTheLastLands {
    inner: ConflictResponderSink,
    state: Arc<WriteOperationState>,
}

impl SinkDecorator for RollsBackAsTheLastLands {
    fn inner(&self) -> &dyn OperationEventSink {
        &self.inner
    }
    fn emit_source_item_done(&self, event: crate::types::WriteSourceItemDoneEvent) {
        self.state.intent().set_for_test(OperationIntent::RollingBack);
        self.inner.emit_source_item_done(event);
    }
}

/// It answered that it was done, so its history said "Copied 1 item" of a copy that was taken back.
#[test]
fn a_copy_rolled_back_after_its_last_file_ends_as_canceled() {
    let rig = Rig::new("endings-late-rollback");
    let state = rig.state();
    let events = RollsBackAsTheLastLands {
        inner: ConflictResponderSink::new(&state, ConflictResolution::Skip, true),
        state: Arc::clone(&state),
    };
    let sources = [rig.write("notes.txt")];

    let config = WriteOperationConfig::default();
    let ended = copy_files_with_progress_inner(
        &events,
        &OperationId::from_wire("op"),
        &state,
        &sources,
        &rig.dst,
        &config,
    );

    assert!(!rig.dst.join("notes.txt").exists(), "it was taken back");
    assert_eq!(
        events.inner.inner.cancelled.lock_ignore_poison().len(),
        1,
        "and said so"
    );
    let status = crate::journal::execution_status_from_error(ended.as_ref().err());
    assert_eq!(status, ExecutionStatus::Canceled);
    assert_eq!(state.endings.header(status).items_done, 0);
}

struct StopsAtTheSecondClash {
    answers: ConflictResponderSink,
    state: Arc<WriteOperationState>,
    seen: AtomicUsize,
    rollback: bool,
}

impl SinkDecorator for StopsAtTheSecondClash {
    fn inner(&self) -> &dyn OperationEventSink {
        &self.answers
    }
    fn emit_conflict(&self, conflict: crate::ArmedConflict) {
        if self.seen.fetch_add(1, Ordering::Relaxed) == 1 {
            let to = if self.rollback {
                OperationIntent::RollingBack
            } else {
                OperationIntent::Stopped
            };
            self.state.intent().set_for_test(to);
        }
        self.answers.emit_conflict(conflict);
    }
}

/// A folder that was merging when the move stopped counts what of it had moved, in the message and in the
/// history alike. It said 0: only a finished merge counted, as the one folder it is.
#[test]
fn a_merge_that_breaks_off_counts_what_it_had_moved() {
    for stop_at in [0, 1, 3] {
        let rig = Rig::new("endings-broken-merge");
        let sources = [rig.write("first.txt"), rig.src.join("album")];
        for name in ["a", "b", "c", "d", "e"] {
            rig.write(&format!("album/{name}.txt"));
            write(&rig.dst, &format!("album/{name}.txt"));
        }
        let state = rig.state();
        let events = StopsAtTheSecondClash {
            answers: ConflictResponderSink::new(&state, ConflictResolution::Overwrite, false),
            state: Arc::clone(&state),
            // It stops at its second clash, so this puts that one `stop_at` clashes in.
            seen: AtomicUsize::new(1usize.wrapping_sub(stop_at)),
            rollback: false,
        };
        let config = WriteOperationConfig {
            conflict_resolution: ConflictResolution::Stop,
            ..WriteOperationConfig::default()
        };

        let ended = run_local_move_engine(false, &events, "op", &state, &sources, &rig.dst, &config);

        assert!(ended.is_err(), "{stop_at}");
        // The clash it stopped at is answered by then, and may still land.
        let stayed = std::fs::read_dir(rig.src.join("album"))
            .expect("the folder stays")
            .count();
        let moved = 5 - stayed;
        assert!(moved > 0 && stayed > 0, "it broke off partway: {moved}");
        let said = events.answers.inner.cancelled.lock_ignore_poison()[0].files_processed;
        assert_eq!(said, 1 + moved, "the message, {moved} into the folder");
        let header = state.endings.header(ExecutionStatus::Canceled);
        assert_eq!(
            header.items_done,
            1 + moved as u64,
            "the history, {moved} into the folder"
        );
        assert!(
            header.item_count >= Some(header.items_done),
            "never more done than there were"
        );
    }
}

/// A folder a rename merged, whose Locked file stayed: the folder still stands, so it isn't one that moved,
/// and what counts is the files that did.
#[cfg(target_os = "macos")] // The seam that calls an item system-locked.
#[test]
fn a_merged_folder_that_a_locked_file_keeps_is_not_a_moved_folder() {
    use crate::locked_sources::test_seam::pretend_system_locked;
    let rig = Rig::new("endings-kept-folder");
    let locked = rig.write("album/locked.txt");
    rig.write("album/one.txt");
    rig.write("album/two.txt");
    write(&rig.dst, "album/there.txt");
    pretend_system_locked(&locked);

    let state = rig.state();
    let complete = completed(&rig.run(Engine::Rename, &state, &[rig.src.join("album")]));

    assert_eq!((complete.files_processed, complete.files_skipped), (3, 1));
    let top = complete.top_level_skipped.expect("a tally");
    assert_eq!((top.folders, top.folders_kept), (0, 1));
    let header = state.endings.header(ExecutionStatus::Done);
    assert_eq!(
        (header.item_count, header.items_done),
        (Some(2), 2),
        "as the message says"
    );
}

/// Locked items the move leaves: a file, and a folder whose files count one by one where the engine
/// copies them, and as the one item it renames where it doesn't.
#[cfg(target_os = "macos")] // The seam that calls an item system-locked.
#[test]
fn a_locked_item_is_the_reason_for_every_file_it_keeps() {
    use crate::locked_sources::test_seam::pretend_system_locked;
    for (engine, in_the_folder) in [(Engine::Staged, 2), (Engine::Rename, 1)] {
        let rig = Rig::new("endings-locked");
        let sources = [
            rig.write("locked.txt"),
            rig.write("album/one.txt").parent().expect("album").to_path_buf(),
            rig.write("clash.txt"),
        ];
        rig.write("album/two.txt");
        write(&rig.dst, "clash.txt");
        pretend_system_locked(&sources[0]);
        pretend_system_locked(&sources[1]);

        let events = rig.run(engine, &rig.state(), &sources);

        let complete = completed(&events);
        assert_eq!(complete.files_skipped, 2 + in_the_folder, "{engine:?}");
        assert_eq!(
            reasons(&complete),
            [(SkipReason::Locked, 1 + in_the_folder)],
            "{engine:?}"
        );
        assert_eq!(
            last_reason(&events, &sources[1]),
            (SourceItemOutcome::Skipped, Some(SkipReason::Locked)),
            "{engine:?}"
        );
        assert!(sources.iter().all(|source| source.exists()), "{engine:?}: all stay");
    }
}

/// Of four picked files one is Locked and stays: the message, the history's title, and what it says
/// was left out agree.
#[cfg(target_os = "macos")] // The seam that calls an item system-locked.
#[test]
fn a_move_that_leaves_a_locked_file_counts_the_ones_that_moved() {
    use crate::locked_sources::test_seam::pretend_system_locked;
    for engine in [Engine::Rename, Engine::Staged] {
        let rig = Rig::new("endings-locked");
        let sources = ["a.txt", "b.txt", "c.txt", "locked.txt"].map(|name| rig.write(name));
        pretend_system_locked(&sources[3]);
        let state = rig.state();

        let complete = completed(&rig.run(engine, &state, &sources));

        let moved = complete.files_processed - complete.files_skipped;
        assert_eq!((moved, complete.files_skipped), (3, 1), "{engine:?}");
        let header = state.endings.header(ExecutionStatus::Done);
        assert_eq!(
            (header.item_count, header.items_done, header.items_skipped),
            (Some(3), 3, 1),
            "{engine:?}"
        );
    }
}
