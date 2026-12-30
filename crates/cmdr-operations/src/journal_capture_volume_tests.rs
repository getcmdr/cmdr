//! Volume (SMB / MTP) capture at the chokepoint: drive the REAL volume
//! copy/move/delete bodies with `InMemoryVolume`s and a temp-DB journal, then
//! read the rows back.
//!
//! Two load-bearing themes:
//!
//! - **Honesty of the volume id.** A volume op's rows carry the REAL volume id,
//!   never the local `"root"` the local helpers bake in — a wrong id would
//!   corrupt history silently.
//! - **Faithfulness of the ledger.** Every destination the operation leaves
//!   behind gets a row, whether the operation completed, was canceled, or
//!   failed, and every leaf carries the size a reversal verifies against.
//!
//! The local-FS siblings live in `journal_capture_tests.rs`.

use cmdr_fs::app_path;
use cmdr_fs::app_path::AppPath;
use cmdr_fs::testing::test_volume_id;
use cmdr_operation_log::types::OperationId;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use super::event_sinks::CollectorEventSink;
use super::journal;
use super::state::WriteOperationState;
use super::types::{VolumeCopyConfig, WriteOperationConfig};
use super::{copy_volumes_with_progress, move_volumes_with_progress};
use crate::testing::{TestOperationLog, TestOperations};

use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeId};
use cmdr_operation_log::store::{open_read_connection, read_operation, read_operation_items};
use cmdr_operation_log::types::{EntryType, ExecutionStatus, Initiator, OpKind, RollbackState, RowRole};

/// An engine journaling into a fresh temp-DB log, and the log; see the twin in
/// `journal_capture_tests.rs`.
fn journaled() -> (TestOperations, TestOperationLog) {
    let log = TestOperationLog::new("journal-capture-volume");
    (TestOperations::journaling_into(&log), log)
}

/// A state on `engine` that reports every progress frame.
fn state(engine: &TestOperations) -> Arc<WriteOperationState> {
    Arc::new(engine.new_operation_state(Duration::ZERO))
}

/// Every distinct `volume_id` among the dirs referenced by `op_id`'s item rows.
/// Scoped to the op rather than the whole `dirs` table, so the claim is about
/// this operation's rows alone.
fn dir_volume_ids(conn: &rusqlite::Connection, op_id: &str) -> Vec<VolumeId> {
    let mut stmt = conn
        .prepare(
            "SELECT DISTINCT d.volume_id FROM dirs d WHERE d.dir_id IN (
                 SELECT source_dir_id FROM operation_items WHERE op_id = ?1
                 UNION
                 SELECT dest_dir_id FROM operation_items WHERE op_id = ?1 AND dest_dir_id IS NOT NULL
             )",
        )
        .expect("prepare");

    stmt.query_map([op_id], |r| r.get::<_, String>(0).map(VolumeId::from_wire))
        .expect("query")
        .collect::<Result<Vec<_>, _>>()
        .expect("collect")
}

fn in_memory(name: &str) -> Arc<InMemoryVolume> {
    Arc::new(InMemoryVolume::new(name).with_space_info(1_000_000, 900_000))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn volume_copy_journals_under_the_real_volume_ids_not_root() {
    let (engine, log) = journaled();
    let jdb = log.db();
    let source = in_memory("Src");
    source.create_file(app_path!("/a.txt"), b"aaa").await.expect("a");
    source.create_file(app_path!("/b.txt"), b"bbbb").await.expect("b");
    let dest = in_memory("Dst");

    let op_id = "op-vol-copy";
    let state = Arc::new(
        engine
            .new_operation_state(Duration::ZERO)
            .with_journal_volumes(test_volume_id("smb-src"), test_volume_id("smb-dst")),
    );
    journal::open_volume_op(
        state.scope(),
        &OperationId::from_wire(op_id),
        OpKind::Copy,
        Initiator::AiClient,
        &test_volume_id("smb-src"),
        Some(&test_volume_id("smb-dst")),
        0,
    );
    copy_volumes_with_progress(
        Arc::new(CollectorEventSink::new()),
        &OperationId::from_wire(op_id),
        &state,
        source as Arc<dyn Volume>,
        &crate::testing::app_paths_of(&[std::path::PathBuf::from("/a.txt"), std::path::PathBuf::from("/b.txt")]),
        dest as Arc<dyn Volume>,
        &crate::testing::app_path_of(Path::new("/")),
        &VolumeCopyConfig::default(),
    )
    .await
    .expect("volume copy");
    journal::finalize_op_recorded(state.scope(), OpKind::Copy, ExecutionStatus::Done, &state.endings);

    let conn = open_read_connection(jdb).expect("read conn");
    let row = read_operation(&conn, &OperationId::from_wire(op_id))
        .expect("read")
        .expect("op row");
    // The operation header carries the REAL volume ids + the AI-client provenance.
    assert_eq!(row.source_volume_id.as_ref(), Some(&test_volume_id("smb-src")));
    assert_eq!(row.dest_volume_id.as_ref(), Some(&test_volume_id("smb-dst")));
    assert_eq!(row.initiator, Initiator::AiClient);
    assert_eq!(row.kind, OpKind::Copy);
    // No overwrite ⇒ rollbackable.
    assert_eq!(row.rollback_state, RollbackState::Rollbackable);

    let items = read_operation_items(&conn, &OperationId::from_wire(op_id), 1000).expect("items");
    assert_eq!(items.len(), 2, "two leaf rows, got {items:?}");
    assert!(items.iter().all(|i| i.row_role == RowRole::RollbackUnit));

    // The honesty invariant: every interned dir is on a REAL volume, never "root".
    let vols = dir_volume_ids(&conn, op_id);
    assert!(
        vols.iter().all(|v| v.as_str() == "smb-src" || v.as_str() == "smb-dst"),
        "volume copy dirs must carry the real volume ids, got {vols:?}"
    );
    assert!(
        !vols.iter().any(|v| v.as_str() == "root"),
        "a volume op must never journal under root"
    );
    assert!(vols.iter().any(|v| v.as_str() == "smb-src") && vols.iter().any(|v| v.as_str() == "smb-dst"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overwriting_volume_copy_finalizes_not_rollbackable() {
    let (engine, log) = journaled();
    let jdb = log.db();
    let source = in_memory("Src");
    source
        .create_file(app_path!("/dup.txt"), b"new")
        .await
        .expect("src dup");
    let dest = in_memory("Dst");
    // Pre-existing dest file with the same name ⇒ the copy overwrites it.
    dest.create_file(app_path!("/dup.txt"), b"old").await.expect("dst dup");

    let op_id = "op-vol-copy-ow";
    let cfg = VolumeCopyConfig {
        conflict_resolution: super::types::ConflictResolution::Overwrite,
        ..Default::default()
    };
    let state = Arc::new(
        engine
            .new_operation_state(Duration::ZERO)
            .with_journal_volumes(test_volume_id("smb-src"), test_volume_id("smb-dst")),
    );
    journal::open_volume_op(
        state.scope(),
        &OperationId::from_wire(op_id),
        OpKind::Copy,
        Initiator::User,
        &test_volume_id("smb-src"),
        Some(&test_volume_id("smb-dst")),
        0,
    );
    copy_volumes_with_progress(
        Arc::new(CollectorEventSink::new()),
        &OperationId::from_wire(op_id),
        &state,
        source as Arc<dyn Volume>,
        &crate::testing::app_paths_of(&[std::path::PathBuf::from("/dup.txt")]),
        dest as Arc<dyn Volume>,
        &crate::testing::app_path_of(Path::new("/")),
        &cfg,
    )
    .await
    .expect("volume copy");
    journal::finalize_op_recorded(state.scope(), OpKind::Copy, ExecutionStatus::Done, &state.endings);

    let conn = open_read_connection(jdb).expect("read conn");
    let row = read_operation(&conn, &OperationId::from_wire(op_id))
        .expect("read")
        .expect("op row");
    // Overwriting an existing dest ⇒ not rollbackable (the original is gone).
    assert_eq!(row.rollback_state, RollbackState::NotRollbackable);
    let items = read_operation_items(&conn, &OperationId::from_wire(op_id), 1000).expect("items");
    assert!(
        items.iter().any(|i| i.overwrote),
        "the overwriting leaf must be flagged, got {items:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cross_volume_move_journals_per_leaf_move_rows() {
    let (engine, log) = journaled();
    let jdb = log.db();
    let source = in_memory("Src");
    source.create_file(app_path!("/one.txt"), b"1").await.expect("one");
    source.create_file(app_path!("/two.txt"), b"22").await.expect("two");
    let dest = in_memory("Dst");
    let landed_on = Arc::clone(&dest);

    let op_id = "op-vol-move";
    let state = Arc::new(
        engine
            .new_operation_state(Duration::ZERO)
            .with_journal_volumes(test_volume_id("smb-src"), test_volume_id("smb-dst")),
    );
    journal::open_volume_op(
        state.scope(),
        &OperationId::from_wire(op_id),
        OpKind::Move,
        Initiator::User,
        &test_volume_id("smb-src"),
        Some(&test_volume_id("smb-dst")),
        0,
    );
    move_volumes_with_progress(
        Arc::new(CollectorEventSink::new()),
        &OperationId::from_wire(op_id),
        &state,
        source as Arc<dyn Volume>,
        &crate::testing::app_paths_of(&[
            std::path::PathBuf::from("/one.txt"),
            std::path::PathBuf::from("/two.txt"),
        ]),
        dest as Arc<dyn Volume>,
        &crate::testing::app_path_of(Path::new("/")),
        &VolumeCopyConfig::default(),
    )
    .await
    .expect("volume move");
    journal::finalize_op_recorded(state.scope(), OpKind::Move, ExecutionStatus::Done, &state.endings);

    let conn = open_read_connection(jdb).expect("read conn");
    let row = read_operation(&conn, &OperationId::from_wire(op_id))
        .expect("read")
        .expect("op row");
    assert_eq!(row.kind, OpKind::Move);
    // A cross-volume move is journaled per leaf: no overwrite ⇒ rollbackable.
    assert_eq!(row.rollback_state, RollbackState::Rollbackable);

    // Per-leaf rows: one `rollback_unit` per moved FILE, source on the source
    // volume, dest on the dest volume.
    let items = read_operation_items(&conn, &OperationId::from_wire(op_id), 1000).expect("items");
    let files: Vec<_> = items.iter().filter(|i| i.entry_type == EntryType::File).collect();
    assert_eq!(files.len(), 2, "one leaf row per moved file, got {items:?}");
    assert!(files.iter().all(|i| i.row_role == RowRole::RollbackUnit));
    let vols = dir_volume_ids(&conn, op_id);
    assert!(
        !vols.iter().any(|v| v.as_str() == "root"),
        "a cross-volume move must never journal under root"
    );
    assert!(vols.iter().any(|v| v.as_str() == "smb-src") && vols.iter().any(|v| v.as_str() == "smb-dst"));
    assert_file_rows_carry_their_landed_mtime(jdb, op_id, &*landed_on, 2).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn volume_delete_journals_per_leaf_under_the_real_volume_id() {
    let (engine, log) = journaled();
    let jdb = log.db();
    let volume = in_memory("Src");
    volume.create_file(app_path!("/gone1.txt"), b"x").await.expect("g1");
    volume.create_file(app_path!("/gone2.txt"), b"yy").await.expect("g2");

    let op_id = "op-vol-delete";
    let state = state(&engine);
    journal::open_volume_op(
        state.scope(),
        &OperationId::from_wire(op_id),
        OpKind::Delete,
        Initiator::User,
        &test_volume_id("smb-src"),
        None,
        0,
    );
    super::delete::delete_volume_files_with_progress_inner(
        volume as Arc<dyn Volume>,
        &test_volume_id("smb-src"),
        &CollectorEventSink::new(),
        &OperationId::from_wire(op_id),
        &state,
        &[
            crate::testing::app_path_of("/gone1.txt".as_ref()),
            crate::testing::app_path_of("/gone2.txt".as_ref()),
        ],
        &WriteOperationConfig::default(),
    )
    .await
    .expect("volume delete");
    journal::finalize_op_recorded(state.scope(), OpKind::Delete, ExecutionStatus::Done, &state.endings);

    let conn = open_read_connection(jdb).expect("read conn");
    let row = read_operation(&conn, &OperationId::from_wire(op_id))
        .expect("read")
        .expect("op row");
    assert_eq!(row.kind, OpKind::Delete);
    // Delete is never rollbackable.
    assert_eq!(row.rollback_state, RollbackState::NotRollbackable);
    let items = read_operation_items(&conn, &OperationId::from_wire(op_id), 1000).expect("items");
    let files: Vec<_> = items.iter().filter(|i| i.entry_type == EntryType::File).collect();
    assert_eq!(files.len(), 2, "one leaf row per deleted file, got {items:?}");
    let vols = dir_volume_ids(&conn, op_id);
    assert_eq!(
        vols,
        vec![test_volume_id("smb-src")],
        "the delete must journal under the real volume id"
    );
}

// ── Faithfulness of the ledger: what a volume transfer leaves behind ─────────
//
// A volume op's rows are the only record a later reversal has. These drive the
// real copy body to a terminal state — completed, canceled mid-directory — and
// then ask the real rollback engine to undo it, asserting on the destination
// that's left. Row assertions alone can't tell a faithful ledger from a
// plausible-looking one; it's the reversal acting on the rows that shows the gap.

use super::event_sinks::OperationEventSink;
use crate::host::testing::FakeVolumes;
use crate::rollback::Reversal;
use cmdr_operation_log::rollback::{RollbackReport, execute_rollback, rollback_operation};
use cmdr_operation_log::types::ItemOutcome;

/// A real volume copy, journaled to a real DB, reversible through the real gate.
struct VolumeLoop {
    /// The engine the copy runs on, journaling into `log`.
    engine: TestOperations,
    log: TestOperationLog,
    vm: FakeVolumes,
    source: Arc<InMemoryVolume>,
    dest: Arc<InMemoryVolume>,
    op_id: String,
    on_clash: crate::types::ConflictResolution,
}

impl VolumeLoop {
    fn new(op_id: &str) -> Self {
        Self::onto(op_id, InMemoryVolume::new("Dst"))
    }

    /// [`Self::new`], copying onto `dest` (given room to write into).
    fn onto(op_id: &str, dest: InMemoryVolume) -> Self {
        let (engine, log) = journaled();

        let source = in_memory("Src");
        let dest = Arc::new(dest.with_space_info(1_000_000, 900_000));
        let vm = FakeVolumes::default();
        vm.register(&test_volume_id("smb-src"), Arc::clone(&source) as Arc<dyn Volume>);
        vm.register(&test_volume_id("smb-dst"), Arc::clone(&dest) as Arc<dyn Volume>);

        VolumeLoop {
            engine,
            log,
            vm,
            source,
            dest,
            op_id: op_id.to_string(),
            on_clash: crate::types::ConflictResolution::default(),
        }
    }

    async fn mkdir(&self, path: &str) {
        self.source
            .create_directory(canon(path))
            .await
            .unwrap_or_else(|e| panic!("mkdir {path}: {e:?}"));
    }

    async fn put(&self, path: &str, contents: &[u8]) {
        self.source
            .create_file(canon(path), contents)
            .await
            .unwrap_or_else(|e| panic!("seed {path}: {e:?}"));
    }

    /// [`Self::put`], last modified at `secs`, like a file not saved this minute.
    async fn put_dated(&self, path: &str, contents: &[u8], secs: u64) {
        self.put(path, contents).await;
        self.source
            .set_modified_at(AppPath::from_normalized(path).expect("a canonical path"), Some(secs));
    }

    /// Run the real cross-volume copy body to completion, bracketed by the
    /// open/finalize the managed driver arranges.
    async fn copy(&self, sources: &[&str]) {
        self.run_copy(sources, |_| Arc::new(CollectorEventSink::new())).await;
    }

    /// [`Self::copy`], stopped once `after_bytes` have moved — a directory source
    /// interrupted with some children already fully written and one in flight.
    async fn copy_stopping_after_bytes(&self, sources: &[&str], after_bytes: u64) {
        self.stop_after(sources, after_bytes, 0).await;
    }

    /// Stops once `after_files` children have LANDED, which is what a test
    /// asserting on the survivors needs: see `StopAfterBytesSink::after_files`
    /// for why a byte threshold alone no longer implies a finished child.
    async fn copy_stopping_after_children(&self, sources: &[&str], after_files: usize) {
        self.stop_after(sources, 0, after_files).await;
    }

    async fn stop_after(&self, sources: &[&str], after_bytes: u64, after_files: usize) {
        self.run_copy(sources, |intent| {
            Arc::new(StopAfterBytesSink {
                inner: CollectorEventSink::new(),
                intent,
                after_bytes,
                after_files,
            })
        })
        .await;
    }

    /// The shared body: build the op state, let `make_events` hang a sink off its
    /// intent, run the copy, finalize.
    async fn run_copy<F>(&self, sources: &[&str], make_events: F)
    where
        F: FnOnce(crate::state::IntentCell) -> Arc<dyn OperationEventSink>,
    {
        let state = Arc::new(
            self.engine
                .new_operation_state(Duration::ZERO)
                .with_journal_volumes(test_volume_id("smb-src"), test_volume_id("smb-dst")),
        );
        let events = make_events(state.intent().clone());
        journal::open_volume_op(
            state.scope(),
            &OperationId::from_wire(self.op_id.as_str()),
            OpKind::Copy,
            Initiator::User,
            &test_volume_id("smb-src"),
            Some(&test_volume_id("smb-dst")),
            sources.len() as u64,
        );
        let paths: Vec<std::path::PathBuf> = sources.iter().map(std::path::PathBuf::from).collect();
        let result = copy_volumes_with_progress(
            events,
            &OperationId::from_wire(&self.op_id),
            &state,
            Arc::clone(&self.source) as Arc<dyn Volume>,
            &crate::testing::app_paths_of(&paths),
            Arc::clone(&self.dest) as Arc<dyn Volume>,
            &crate::testing::app_path_of(Path::new("/")),
            &VolumeCopyConfig {
                progress_interval_ms: 0,
                conflict_resolution: self.on_clash,
                ..VolumeCopyConfig::default()
            },
        )
        .await;
        journal::finalize_op_recorded(
            state.scope(),
            OpKind::Copy,
            journal::execution_status_from_error(result.as_ref().err().map(|f| &f.error)),
            &state.endings,
        );
    }

    fn items(&self) -> Vec<cmdr_operation_log::store::OperationItemRow> {
        let conn = open_read_connection(self.log.db()).expect("read conn");
        read_operation_items(&conn, &OperationId::from_wire(&self.op_id), 1_000).expect("items")
    }

    /// The dest paths this operation journaled, by entry type.
    fn journaled_dests(&self, entry_type: EntryType) -> Vec<String> {
        let conn = open_read_connection(self.log.db()).expect("read conn");
        let detail = cmdr_operation_log::query::get_operation(&conn, &OperationId::from_wire(&self.op_id), 1_000, 0)
            .expect("read detail")
            .expect("the copy is journaled");
        let mut out: Vec<String> = detail
            .items
            .iter()
            .filter(|i| i.entry_type == entry_type)
            .filter_map(|i| i.dest_path.clone())
            .collect();
        out.sort();
        out
    }

    /// Ask for the reversal the way the app does: the gate decides, then the engine runs.
    async fn rollback(&self) -> RollbackReport {
        let writer = self.log.writer();
        let plan = rollback_operation(
            &self.vm,
            writer,
            &OperationId::from_wire(self.op_id.as_str()),
            |_plan| Ok(()),
        )
        .expect("the copy is reversible");
        let reversal = Reversal::on(&self.engine, "volume-journal-test");
        execute_rollback(
            &self.vm,
            writer,
            &plan.original,
            &plan.inverse_op_id,
            Initiator::User,
            reversal.runner(),
        )
        .await
    }

    /// Every FILE path that survives under `root` on the destination volume.
    async fn dest_files_under(&self, root: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut stack = vec![root.to_string()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = self.dest.list_directory(canon(&dir), None).await else {
                continue;
            };
            for e in entries {
                let child = if dir == "/" {
                    format!("/{}", e.name.wire())
                } else {
                    format!("{dir}/{}", e.name.wire())
                };
                if e.is_directory {
                    stack.push(child);
                } else {
                    out.push(child);
                }
            }
        }
        out.sort();
        out
    }
}

/// Trips the operation's intent once the copy has moved `after_bytes` bytes, so
/// a directory source is interrupted with some children already fully written.
struct StopAfterBytesSink {
    inner: CollectorEventSink,
    intent: crate::state::IntentCell,
    after_bytes: u64,
    /// How many CHILDREN must have landed before the stop fires, on top of the
    /// byte threshold.
    ///
    /// ❗ Bytes alone can't express "at least one child is on disk". The
    /// reported byte total includes what the in-flight leaves have streamed
    /// (`transfer_driver/progress.rs`), so a subtree copying several files at
    /// once crosses any byte threshold with every one of them still unfinished,
    /// and a test asserting on survivors then finds none. `files_done` counts
    /// COMPLETED leaves, which is the thing those tests actually need.
    after_files: usize,
}

impl OperationEventSink for StopAfterBytesSink {
    fn emit_progress(&self, event: crate::types::WriteProgressEvent) {
        if event.phase == crate::types::WriteOperationPhase::Copying
            && event.bytes_done >= self.after_bytes
            && event.files_done >= self.after_files
        {
            // `OperationIntent::Stopped` = 2: keep what's copied, clean the partial.
            self.intent.set_for_test(crate::OperationIntent::Stopped);
        }
        self.inner.emit_progress(event);
    }
    fn emit_settled(&self, e: crate::types::WriteSettledEvent) {
        self.inner.emit_settled(e);
    }
    fn emit_complete(&self, e: crate::types::WriteCompleteEvent) {
        self.inner.emit_complete(e);
    }
    fn emit_cancelled(&self, e: crate::types::WriteCancelledEvent) {
        self.inner.emit_cancelled(e);
    }
    fn emit_error(&self, e: crate::types::WriteErrorEvent) {
        self.inner.emit_error(e);
    }
    fn emit_conflict(&self, e: crate::ArmedConflict) {
        self.inner.emit_conflict(e);
    }
    fn emit_conflict_resolved(&self, e: crate::types::WriteConflictResolvedEvent) {
        self.inner.emit_conflict_resolved(e);
    }
    fn emit_source_item_done(&self, _e: crate::types::WriteSourceItemDoneEvent) {}
    fn emit_scan_progress(&self, _e: crate::types::ScanProgressEvent) {}
    fn emit_scan_conflict(&self, _c: crate::types::ConflictInfo) {}
    fn emit_dry_run_complete(&self, _r: crate::types::DryRunResult) {}
}

/// Reversing an SMB/MTP FOLDER copy has to put the folder's inner files back
/// too. Inner leaves recorded no snapshot at all, so every one of them verified
/// as `UnverifiablePrecondition` and skipped: the reversal removed the top level
/// and left the whole tree of copies behind.
///
/// Recording the byte count each leaf already reported is enough — `verify_snapshot`
/// is flat over the row, so a size-only leaf verifies and reverses.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_volume_folder_copy_reverses_every_file_inside_it() {
    let fixture = VolumeLoop::new("op-vol-folder-reverse");
    fixture.mkdir("/album").await;
    fixture.mkdir("/album/inner").await;
    fixture.put("/album/one.txt", b"first").await;
    fixture.put("/album/two.txt", b"second!!").await;
    fixture.put("/album/inner/three.txt", b"third").await;

    fixture.copy(&["/album"]).await;
    assert_eq!(
        fixture.dest_files_under("/album").await,
        vec!["/album/inner/three.txt", "/album/one.txt", "/album/two.txt"],
        "the copy landed the whole folder"
    );

    // Every inner leaf carries the size it was written with, so the recheck has
    // something to verify against.
    let leaves = fixture.items();
    let files: Vec<_> = leaves.iter().filter(|i| i.entry_type == EntryType::File).collect();
    assert_eq!(files.len(), 3, "one row per inner leaf, got {leaves:?}");
    assert!(
        files.iter().all(|i| i.size.is_some()),
        "an inner leaf with no snapshot can never be verified, so it can never be reversed: {files:?}"
    );

    let report = fixture.rollback().await;
    assert_eq!(
        report.skipped, 0,
        "no inner leaf may be skipped as unverifiable, got {report:?}"
    );
    assert_eq!(
        fixture.dest_files_under("/album").await,
        Vec::<String>::new(),
        "every copied file is gone"
    );
    assert!(
        !fixture.dest.exists(app_path!("/album")).await,
        "and so is the folder the copy created"
    );
}

/// A canceled copy keeps what it wrote, including the destination directories it
/// wrote into. Those were journaled only on the success path, so a canceled
/// operation had zero `dir` rows and its reversal left the whole destination
/// skeleton standing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_canceled_volume_copy_still_journals_the_directories_it_created() {
    let fixture = VolumeLoop::new("op-vol-cancel-dirs");
    fixture.mkdir("/album").await;
    for i in 0..4 {
        fixture.put(&format!("/album/f{i}.bin"), &vec![b'x'; 200_000]).await;
    }

    fixture.copy_stopping_after_children(&["/album"], 1).await;

    assert!(
        fixture.dest.exists(app_path!("/album")).await,
        "a canceled copy keeps the directory something landed in"
    );
    let dirs = fixture.journaled_dests(EntryType::Dir);
    assert_eq!(
        dirs,
        vec!["/album".to_string()],
        "the directory the copy created owes a row even though the copy was canceled, got {:?}",
        fixture.items()
    );
}

/// The folder of a source nothing landed from goes with the cancel, so history has no row for it
/// either: a reversal would look for a folder that isn't there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_a_cancel_takes_back_has_no_row() {
    let fixture = VolumeLoop::new("op-vol-cancel-empty-dir");
    fixture.mkdir("/album").await;
    fixture.put("/album/one.bin", &vec![b'x'; 400_000]).await;

    fixture.copy_stopping_after_bytes(&["/album"], 1).await;

    assert!(!fixture.dest.exists(app_path!("/album")).await, "nothing landed in it");
    assert_eq!(fixture.journaled_dests(EntryType::Dir), Vec::<String>::new());
}

/// The CONCURRENT driver's half of the same claim. Three top-level sources put the
/// copy on `copy_concurrent.rs` (`source_paths.len() >= 3`), whose interrupted
/// sources come back through `record_failure` rather than the serial `Err` arm —
/// a second place that has to journal, and one the single-source case above
/// never reaches.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_interrupted_concurrent_volume_copy_journals_every_child_it_finished() {
    let fixture = VolumeLoop::new("op-vol-interrupted-concurrent");
    for album in ["a", "b", "c"] {
        fixture.mkdir(&format!("/{album}")).await;
        for i in 0..3 {
            fixture.put(&format!("/{album}/f{i}.bin"), &vec![b'x'; 80_000]).await;
        }
    }

    fixture.copy_stopping_after_children(&["/a", "/b", "/c"], 1).await;

    let survivors = fixture.dest_files_under("/").await;
    assert!(
        !survivors.is_empty(),
        "the fixture must leave at least one finished child behind"
    );
    assert_eq!(
        fixture.journaled_dests(EntryType::File),
        survivors,
        "every destination the canceled copy left behind owes a row, got {:?}",
        fixture.items()
    );
}

/// Volume journaling happens per top-level source at COMPLETION, so a
/// directory source interrupted mid-stream contributed no rows at all — every
/// child it had already finished existed on disk and nowhere in the journal, and
/// a reversal from history left them behind.
///
/// The claim under test is the strong one: every destination file that survives
/// the cancel has a row.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_interrupted_volume_folder_copy_journals_every_child_it_finished() {
    let fixture = VolumeLoop::new("op-vol-interrupted-children");
    fixture.mkdir("/album").await;
    for i in 0..4 {
        fixture.put(&format!("/album/f{i}.bin"), &vec![b'x'; 200_000]).await;
    }

    fixture.copy_stopping_after_children(&["/album"], 1).await;

    let survivors = fixture.dest_files_under("/album").await;
    assert!(
        !survivors.is_empty(),
        "the fixture must leave at least one finished child behind"
    );
    let journaled = fixture.journaled_dests(EntryType::File);
    assert_eq!(
        journaled,
        survivors,
        "every destination the canceled copy left behind owes a row, got {:?}",
        fixture.items()
    );
    assert!(
        fixture.items().iter().all(|i| i.outcome == ItemOutcome::Done),
        "the rows name committed files, so they're Done"
    );
}

/// A file on the destination a volume copy wrote, rewritten since with the same
/// length but different bytes and a later modified time: a VM disk image, a SQLite
/// database, a re-saved document.
async fn edit_in_place_keeping_its_length(dest: &InMemoryVolume, path: &str, bytes: &[u8]) {
    let at = canon(path);
    let landed = dest.get_metadata(at).await.expect("the copy landed");
    assert_eq!(landed.size, Some(bytes.len() as u64), "the edit keeps the length");
    dest.delete(at).await.expect("delete");
    dest.create_file(at, bytes).await.expect("rewrite");
    dest.set_modified_at(
        AppPath::from_normalized(path).expect("a canonical path"),
        landed.modified_at.map(|secs| secs + 3_600),
    );
}

/// Every FILE row of `op_id` records the landed file's OWN modified time, read back
/// from the destination, so a reversal verifies size AND mtime. Size alone passed a
/// same-length edit and deleted it with the user's changes.
async fn assert_file_rows_carry_their_landed_mtime(db: &Path, op_id: &str, dest: &dyn Volume, files: usize) {
    let conn = open_read_connection(db).expect("read conn");
    let detail = cmdr_operation_log::query::get_operation(&conn, &OperationId::from_wire(op_id), 1_000, 0)
        .expect("read detail")
        .expect("the transfer is journaled");
    let rows: Vec<_> = detail
        .items
        .into_iter()
        .filter(|i| i.entry_type == EntryType::File)
        .collect();
    assert_eq!(rows.len(), files, "{rows:?}");
    for row in rows {
        let at = row.dest_path.clone().expect("a transfer row names its destination");
        let landed = dest.get_metadata(canon(&at)).await.expect("landed");
        let landed_mtime = landed.modified_at.map(|secs| secs as i64);
        assert!(landed_mtime.is_some(), "the double reports an mtime for {at}");
        assert_eq!(row.mtime, landed_mtime, "the row must record the landed mtime of {at}");
    }
}

/// Two sources take the SERIAL driver (`copy_serial.rs`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_serial_volume_copy_records_each_landed_files_own_modified_time() {
    let fixture = VolumeLoop::new("op-vol-mtime-serial");
    fixture.mkdir("/album").await;
    fixture.mkdir("/album/inner").await;
    fixture.put("/album/one.txt", b"first").await;
    fixture.put("/album/inner/two.txt", b"second").await;
    fixture.put("/loose.txt", b"loose").await;

    fixture.copy(&["/album", "/loose.txt"]).await;

    assert_file_rows_carry_their_landed_mtime(fixture.log.db(), &fixture.op_id, &*fixture.dest, 3).await;
}

/// Three sources take the CONCURRENT driver (`copy_concurrent.rs`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_concurrent_volume_copy_records_each_landed_files_own_modified_time() {
    let fixture = VolumeLoop::new("op-vol-mtime-concurrent");
    fixture.mkdir("/album").await;
    fixture.mkdir("/album/inner").await;
    fixture.put("/album/one.txt", b"first").await;
    fixture.put("/album/inner/two.txt", b"second").await;
    fixture.put("/loose.txt", b"loose").await;
    fixture.put("/extra.txt", b"extra").await;

    fixture.copy(&["/album", "/loose.txt", "/extra.txt"]).await;

    assert_file_rows_carry_their_landed_mtime(fixture.log.db(), &fixture.op_id, &*fixture.dest, 4).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_volume_copy_keeps_a_file_edited_since_at_the_same_length() {
    let fixture = VolumeLoop::new("op-vol-same-length-edit");
    fixture.mkdir("/album").await;
    fixture.put("/album/disk.img", b"original").await;
    fixture.put("/notes.db", b"version1").await;
    fixture.copy(&["/album", "/notes.db"]).await;

    edit_in_place_keeping_its_length(&fixture.dest, "/album/disk.img", b"EDITED!!").await;
    edit_in_place_keeping_its_length(&fixture.dest, "/notes.db", b"version2").await;
    let report = fixture.rollback().await;

    use cmdr_operation_log::types::SkipReason;
    let skips: Vec<_> = report.skips.iter().map(|group| (group.reason, group.count)).collect();
    assert_eq!(
        skips,
        vec![(SkipReason::Drift, 2), (SkipReason::DirNotEmpty, 1)],
        "both edits drifted, so the folder holding one stays too: {report:?}"
    );
    assert_eq!(
        fixture.dest_files_under("/").await,
        vec!["/album/disk.img", "/notes.db"],
        "both edited files survive the undo"
    );
}

/// When the files were last saved, and when the store says they were uploaded:
/// days apart, like any file not saved seconds before its copy.
const SAVED_SECS: u64 = 1_700_000_000;
const UPLOADED_SECS: u64 = SAVED_SECS + 3 * 86_400;

/// A destination shaped like S3: each write publishes whole at its final name,
/// its listing reports each object's upload time while `get_metadata` (a HEAD)
/// answers the source's own date the copy stored, and its write reports that
/// landed date.
fn object_store() -> InMemoryVolume {
    InMemoryVolume::new("Bucket")
        .with_whole_publish()
        .with_listing_upload_time(UPLOADED_SECS)
        .with_landed_times_reported()
}

/// #651: the rows of a folder copy recorded the listing's upload time, the undo
/// rechecked with `get_metadata` and found the source's date, and every file
/// skipped as edited since: the undo reversed nothing. The rows record what the
/// write reported, the time the recheck reads.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_folder_copy_onto_a_store_listing_upload_times_reverses_every_file() {
    let fixture = VolumeLoop::onto("op-vol-upload-listing", object_store());
    fixture.mkdir("/album").await;
    fixture.mkdir("/album/inner").await;
    fixture.put_dated("/album/one.txt", b"first", SAVED_SECS).await;
    fixture.put_dated("/album/inner/two.txt", b"second", SAVED_SECS).await;
    fixture.put_dated("/loose.txt", b"loose", SAVED_SECS).await;

    fixture.copy(&["/album", "/loose.txt"]).await;
    assert_file_rows_carry_their_landed_mtime(fixture.log.db(), &fixture.op_id, &*fixture.dest, 3).await;

    let report = fixture.rollback().await;
    assert_eq!(report.skipped, 0, "nothing was edited since the copy: {report:?}");
    assert_eq!(
        fixture.dest_files_under("/").await,
        Vec::<String>::new(),
        "every copied file is gone"
    );
}

/// The concurrent driver's half of the same claim.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_concurrent_folder_copy_onto_a_store_listing_upload_times_records_the_rechecked_time() {
    let fixture = VolumeLoop::onto("op-vol-upload-listing-concurrent", object_store());
    for album in ["/a", "/b", "/c"] {
        fixture.mkdir(album).await;
        fixture.put_dated(&format!("{album}/f.txt"), b"bytes", SAVED_SECS).await;
    }

    fixture.copy(&["/a", "/b", "/c"]).await;

    assert_file_rows_carry_their_landed_mtime(fixture.log.db(), &fixture.op_id, &*fixture.dest, 3).await;
}

/// A stopped folder copy reads nothing back (a stop never waits on the share),
/// so its finished children's rows carry the time their writes reported, which
/// costs nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_interrupted_folder_copy_records_the_landed_times_its_writes_reported() {
    let fixture = VolumeLoop::onto("op-vol-upload-listing-stopped", object_store());
    fixture.mkdir("/album").await;
    for i in 0..4 {
        fixture
            .put_dated(&format!("/album/f{i}.bin"), &vec![b'x'; 200_000], SAVED_SECS)
            .await;
    }

    fixture.copy_stopping_after_children(&["/album"], 1).await;

    let survivors = fixture.dest_files_under("/album").await;
    assert!(
        !survivors.is_empty(),
        "the fixture must leave at least one finished child behind"
    );
    assert_file_rows_carry_their_landed_mtime(fixture.log.db(), &fixture.op_id, &*fixture.dest, survivors.len()).await;
    // And each one's original, for the undo to check before it deletes the copy.
    let originals: Vec<_> = fixture
        .items()
        .iter()
        .filter(|item| item.entry_type == EntryType::File)
        .map(|item| item.source_mtime)
        .collect();
    assert_eq!(originals, vec![Some(SAVED_SECS as i64); survivors.len()]);
}

/// An undo reverses the links a copy landed, selected and nested, on the row's
/// landed time alone: a link has no size to record. A selected link's row names
/// the link itself on both sides (#624).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_copy_removes_the_links_it_landed() {
    let fixture = VolumeLoop::onto("op-vol-links", InMemoryVolume::new("Dst").with_links());
    fixture.mkdir("/album").await;
    fixture.put("/album/a.jpg", b"aaa").await;
    fixture
        .source
        .plant_symlink(Path::new("/album/nested"), Path::new("a.jpg"));
    fixture
        .source
        .plant_symlink(Path::new("/alone"), Path::new("/anywhere"));
    fixture.copy(&["/album", "/alone"]).await;
    assert_eq!(
        fixture
            .dest
            .read_link_target(app_path!("/alone"))
            .await
            .expect("the link landed")
            .as_deref(),
        Some(Path::new("/anywhere"))
    );
    let dests = fixture.journaled_dests(EntryType::File);
    assert!(dests.contains(&"/alone".to_string()), "{dests:?}");
    assert!(dests.contains(&"/album/nested".to_string()), "{dests:?}");

    let report = fixture.rollback().await;

    assert_eq!(report.skipped, 0, "{report:?}");
    assert_eq!(fixture.dest_files_under("/").await, Vec::<String>::new());
}

/// A file that landed as `a (1).txt` beside a taken name came from `a.txt`: the history says so,
/// and the undo finds that original and takes the copy back. Naming the landing on both sides
/// named an original that isn't there, so the undo kept the copy. Both copy drivers, a link, and a
/// file under the same name as the landing's, whose row must stay its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_that_kept_both_names_goes_back_whole() {
    for extra in [&[][..], &["/x.txt", "/y.txt"]] {
        let what = format!("{} sources", 1 + extra.len());
        let mut fixture = VolumeLoop::onto(&format!("op-vol-kept-both-{}", extra.len()), {
            InMemoryVolume::new("Dst").with_links()
        });
        fixture.on_clash = crate::types::ConflictResolution::Rename;
        fixture.mkdir("/album").await;
        fixture.mkdir("/album/sub").await;
        fixture.put_dated("/album/a.txt", b"ours", 1_000).await;
        fixture.put_dated("/album/b.txt", b"b", 2_000).await;
        fixture.put_dated("/album/sub/a.txt", b"deep", 3_000).await;
        fixture
            .source
            .plant_symlink(Path::new("/album/link"), Path::new("a.txt"));
        for file in extra {
            fixture.put(file, b"extra").await;
        }
        for folder in ["/album", "/album/sub"] {
            fixture.dest.create_directory(canon(folder)).await.expect("theirs");
        }
        let theirs = ["/album/a.txt", "/album/link", "/album/sub/a.txt"];
        for file in theirs {
            fixture.dest.create_file(canon(file), b"theirs").await.expect("theirs");
        }

        let sources: Vec<&str> = ["/album"].into_iter().chain(extra.iter().copied()).collect();
        fixture.copy(&sources).await;

        let conn = open_read_connection(fixture.log.db()).expect("read conn");
        let detail = cmdr_operation_log::query::get_operation(&conn, &OperationId::from_wire(&fixture.op_id), 1_000, 0)
            .expect("read detail")
            .expect("the copy is journaled");
        let mut ends: Vec<(String, String)> = detail
            .items
            .iter()
            .filter(|item| item.entry_type == EntryType::File)
            .filter_map(|item| Some((item.dest_path.clone()?, item.source_path.clone())))
            .filter(|(landed, _)| landed.starts_with("/album"))
            .collect();
        ends.sort();
        let expected = [
            ("/album/a (1).txt", "/album/a.txt"),
            ("/album/b.txt", "/album/b.txt"),
            ("/album/link (1)", "/album/link"),
            ("/album/sub/a (1).txt", "/album/sub/a.txt"),
        ]
        .map(|(landed, original)| (landed.to_string(), original.to_string()));
        assert_eq!(ends, expected, "{what}");

        let report = fixture.rollback().await;

        assert_eq!(report.skipped, 0, "{what}: {report:?}");
        assert_eq!(
            fixture.dest_files_under("/").await,
            theirs,
            "{what}: only theirs is left"
        );
    }
}

/// A canonical app path the test spells as text.
fn canon(path: &str) -> &AppPath {
    AppPath::from_normalized(path).expect("a canonical path")
}
