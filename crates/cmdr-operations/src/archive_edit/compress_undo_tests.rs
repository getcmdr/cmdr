//! Undoing a compress deletes the archive permanently, so it first proves every original
//! it packed is still in place and unchanged (`crates/cmdr-operation-log/DETAILS.md` § "A
//! compress's originals must still be there"). Compress a folder, delete the folder, then
//! undo the compress: without this check the undo removed the only copy left.
//!
//! These cells run a real compress on a real disk through the real journal and the real
//! gate. The planner's own edges (an older journal, a lossy one, a volume that can't
//! answer) are in `rollback/planner_tests/compress_originals_tests.rs`.

use super::test_support::*;
use crate::host::testing::FakeVolumes;
use crate::rollback::Reversal;
use cmdr_local::LocalVolume;
use cmdr_operation_log::query::{BackfillRegistry, OperationTreeRequest, operation_tree};
use cmdr_operation_log::rollback::{RollbackRefusal, RollbackReport, execute_rollback, rollback_operation};
use cmdr_operation_log::store::{OperationItemRow, open_read_connection, read_operation, read_operation_items};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OperationId, RollbackState, SkipReason};

/// Well in the past, so a file saved again since carries a visibly later date.
const OLD: u64 = 1_500_000_000;

/// A disk holding `one.txt` and `album/` (with `two.txt` and `raw/three.txt` in it), and
/// another that got the archive of all of it.
struct CompressedRig {
    log: TestOperationLog,
    engine: TestOperations,
    volumes: FakeVolumes,
    op_id: OperationId,
    source: PathBuf,
    archive: PathBuf,
    archive_bytes: Vec<u8>,
    _tmp: tempfile::TempDir,
}

fn write_old(path: &Path, bytes: &[u8]) {
    std::fs::write(path, bytes).expect("write fixture");
    pin_date(path, OLD);
}

fn pin_date(path: &Path, seconds: u64) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .expect("open to date")
        .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(seconds))
        .expect("pin the date");
}

fn local(name: &str, root: &Path) -> Arc<dyn Volume> {
    Arc::new(LocalVolume::local_folder(
        name,
        root.to_path_buf(),
        crate::host::testing::pane_order_host(),
    ))
}

impl CompressedRig {
    async fn new() -> Self {
        Self::new_with(|_source| {}).await
    }

    /// [`Self::new`] with `prepare` run over the source folder before the compress.
    async fn new_with(prepare: impl FnOnce(&Path)) -> Self {
        let tmp = tempfile::tempdir().expect("tempdir");
        let source = tmp.path().join("card");
        let backup = tmp.path().join("backup");
        std::fs::create_dir_all(source.join("album").join("raw")).expect("mk the source");
        std::fs::create_dir_all(&backup).expect("mk the destination");
        write_old(&source.join("one.txt"), b"first");
        write_old(&source.join("album").join("two.txt"), b"second");
        write_old(&source.join("album").join("raw").join("three.txt"), b"third");
        prepare(&source);

        let log = TestOperationLog::opened("compress-undo");
        let engine = TestOperations::journaling_into(&log);
        let volumes = FakeVolumes::default();
        for registry in [engine.volumes().as_ref(), &volumes] {
            registry.register("card", local("Card", &source));
            registry.register("backup", local("Backup", &backup));
        }

        let archive = backup.join("bundle.zip");
        let start = engine
            .compress_start(
                Arc::new(CollectorEventSink::new()) as Arc<dyn OperationEventSink>,
                engine.volumes().get("card").expect("the source volume"),
                vec![source.join("one.txt"), source.join("album")],
                archive.clone(),
                "backup".to_string(),
                ConflictResolution::Stop,
                0,
                None,
                None,
                Initiator::User,
            )
            .await
            .expect("start compress");
        let db = log.db().to_path_buf();
        wait_until_async(Duration::from_secs(10), "the compress to finish", || {
            open_read_connection(&db)
                .ok()
                .and_then(|conn| {
                    read_operation(&conn, &OperationId::from_wire(&start.operation_id))
                        .ok()
                        .flatten()
                })
                .is_some_and(|row| row.execution_status == ExecutionStatus::Done)
        })
        .await;
        Self {
            log,
            engine,
            volumes,
            op_id: OperationId::from_wire(start.operation_id),
            source,
            archive_bytes: std::fs::read(&archive).expect("the archive landed"),
            archive,
            _tmp: tmp,
        }
    }

    /// Asks for the undo the way the app does: the gate decides, then the engine runs.
    async fn undo_on(&self, volumes: &FakeVolumes) -> Result<RollbackReport, RollbackRefusal> {
        let plan = rollback_operation(volumes, self.log.writer(), &self.op_id, |_plan| Ok(()))?;
        let reversal = Reversal::on(&self.engine, "compress-undo");
        Ok(execute_rollback(
            volumes,
            self.log.writer(),
            &plan.original,
            &plan.inverse_op_id,
            Initiator::User,
            reversal.runner(),
        )
        .await)
    }

    async fn undo(&self) -> RollbackReport {
        self.undo_on(&self.volumes).await.expect("the gate lets it through")
    }

    fn items(&self) -> Vec<OperationItemRow> {
        let conn = open_read_connection(self.log.db()).expect("read conn");
        read_operation_items(&conn, &self.op_id, 100).expect("items")
    }

    /// The original the history names on the archive's row.
    fn held_by(&self) -> Option<String> {
        let conn = open_read_connection(self.log.db()).expect("read conn");
        let request: OperationTreeRequest = serde_json::from_value(serde_json::json!({
            "expanded": [], "selection": null, "cursor": null, "offset": 0, "limit": 10,
        }))
        .expect("a request as the dialog sends it");
        let view = operation_tree(&conn, &self.op_id, &request, &BackfillRegistry::default())
            .expect("the tree reads")
            .expect("the operation is there");
        let [row] = view.rows.as_slice() else {
            panic!("the archive is the one row: {view:?}")
        };
        row.held_by_original.clone()
    }

    /// The undo left the archive byte for byte, and said why wherever a refused copy
    /// undo does: in the report, and on the row the history shows.
    fn assert_kept(&self, report: &RollbackReport, reason: SkipReason, case: &str) {
        assert_eq!(
            std::fs::read(&self.archive).ok().as_ref(),
            Some(&self.archive_bytes),
            "{case}: the archive may be the only copy left, so it stays whole"
        );
        assert_eq!((report.reversed, report.skipped), (0, 1), "{case}: {report:?}");
        assert_eq!(report.skips.len(), 1, "{case}: {report:?}");
        assert_eq!(report.skips[0].reason, reason, "{case}");
        assert_eq!(report.skips[0].example_name, "bundle.zip", "{case}");
        assert_eq!(report.final_state, RollbackState::PartiallyRolledBack, "{case}");
        let items = self.items();
        assert_eq!(items.len(), 1, "{case}: the archive is the one row the history lists");
        assert_eq!(items[0].rollback_skip_reason, Some(reason), "{case}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_compress_with_every_original_in_place_removes_the_archive() {
    let rig = CompressedRig::new().await;

    let report = rig.undo().await;

    assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
    assert_eq!((report.reversed, report.skipped), (1, 0));
    assert!(!rig.archive.exists(), "the originals make the archive redundant");
    assert_eq!(std::fs::read(rig.source.join("one.txt")).expect("kept"), b"first");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_compress_keeps_the_archive_when_an_original_is_gone() {
    type Loss = fn(&Path);
    let losses: [(&str, Loss); 4] = [
        ("everything", |source| {
            std::fs::remove_file(source.join("one.txt")).expect("rm");
            std::fs::remove_dir_all(source.join("album")).expect("rm");
        }),
        ("a selected file", |source| {
            std::fs::remove_file(source.join("one.txt")).expect("rm");
        }),
        ("one file deep inside a selected folder", |source| {
            std::fs::remove_file(source.join("album").join("raw").join("three.txt")).expect("rm");
        }),
        ("a renamed folder", |source| {
            std::fs::rename(source.join("album"), source.join("album-2")).expect("mv");
        }),
    ];
    for (case, lose) in losses {
        let rig = CompressedRig::new().await;
        lose(&rig.source);

        let report = rig.undo().await;

        rig.assert_kept(&report, SkipReason::OriginalGone, case);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_compress_keeps_the_archive_when_an_original_changed_since() {
    type Change = fn(&Path);
    let changes: [(&str, Change); 4] = [
        ("saved at another size", |file| {
            write_old(file, b"second, and then some")
        }),
        // The size alone can't tell: the archive holds the only copy of the old text.
        ("saved at the same size", |file| {
            std::fs::write(file, b"SECOND").expect("save");
            pin_date(file, OLD + 60);
        }),
        ("replaced by an older version", |file| {
            std::fs::write(file, b"SECOND").expect("save");
            pin_date(file, OLD - 60);
        }),
        ("a folder now", |file| {
            std::fs::remove_file(file).expect("rm");
            std::fs::create_dir(file).expect("mkdir");
        }),
    ];
    for (case, change) in changes {
        let rig = CompressedRig::new().await;
        change(&rig.source.join("album").join("two.txt"));

        let report = rig.undo().await;

        rig.assert_kept(&report, SkipReason::OriginalGone, case);
    }
}

/// The gate names the missing drive, as it does for a copy, and nothing runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_compress_keeps_the_archive_when_the_originals_drive_isnt_connected() {
    let rig = CompressedRig::new().await;
    let unplugged = FakeVolumes::default();
    unplugged.register("backup", rig.volumes.get("backup").expect("the archive's volume"));

    let refusal = rig.undo_on(&unplugged).await.expect_err("the gate refuses");

    assert_eq!(
        refusal,
        RollbackRefusal::VolumeUnavailable {
            volume_id: "card".to_string()
        }
    );
    assert_eq!(std::fs::read(&rig.archive).expect("kept"), rig.archive_bytes);

    // Plugged back in, the undo goes through.
    let report = rig.undo().await;
    assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
    assert!(!rig.archive.exists());
}

/// What the archive never held doesn't matter to its undo: a file added next to the
/// originals since leaves every packed one in place.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_added_beside_the_originals_doesnt_hold_the_archive_back() {
    let rig = CompressedRig::new().await;
    std::fs::write(rig.source.join("album").join("four.txt"), b"new").expect("add");

    let report = rig.undo().await;

    assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
    assert!(!rig.archive.exists());
}

/// One file of thousands can hold the archive back, so the history names it, and each undo
/// names what IT found.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_history_names_the_original_that_kept_the_archive() {
    let rig = CompressedRig::new().await;
    let named = |path: &Path| Some(crate::testing::app_path_of(path).wire().to_string());
    let deep = rig.source.join("album").join("raw").join("three.txt");
    let aside = rig.source.join("aside.txt");
    std::fs::rename(&deep, &aside).expect("mv");
    rig.undo().await;
    assert_eq!(rig.held_by(), named(&deep));

    std::fs::rename(&aside, &deep).expect("mv back");
    let selected = rig.source.join("one.txt");
    std::fs::remove_file(&selected).expect("rm");
    rig.undo().await;
    assert_eq!(rig.held_by(), named(&selected));

    // The archive's own change is another reason, and no original is to blame for it.
    write_old(&rig.archive, b"added to since");
    rig.undo().await;
    assert_eq!(rig.held_by(), None);
}

/// "Roll back the rest" checks again: once the original is back, the archive goes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finishing_the_undo_removes_the_archive_once_the_original_is_back() {
    let rig = CompressedRig::new().await;
    let aside = rig.source.join("aside.txt");
    std::fs::rename(rig.source.join("one.txt"), &aside).expect("mv");
    let report = rig.undo().await;
    rig.assert_kept(&report, SkipReason::OriginalGone, "moved aside");

    std::fs::rename(&aside, rig.source.join("one.txt")).expect("mv back");
    let report = rig.undo().await;

    assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
    assert!(!rig.archive.exists());
}

/// A link is left out of the archive, so it's nobody's only copy and its going away since
/// holds nothing back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_originals_are_what_was_packed_never_what_was_left_out() {
    if cmdr_fs::testing::skip_without_symlinks() {
        return;
    }
    let tmp = tempfile::tempdir().expect("tempdir");
    write_old(&tmp.path().join("target.txt"), b"elsewhere");
    let rig = CompressedRig::new_with(|source| {
        cmdr_fs::testing::symlink(tmp.path().join("target.txt"), source.join("album").join("link.txt"))
            .expect("a link");
    })
    .await;
    std::fs::remove_file(rig.source.join("album").join("link.txt")).expect("rm the link");

    let report = rig.undo().await;

    assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
    assert!(!rig.archive.exists());
}
