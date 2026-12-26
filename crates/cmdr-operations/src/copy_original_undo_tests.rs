//! Undoing a copy deletes it for good, so it has to notice an original edited since, even
//! one whose size stayed the same (#2222), and still remove every copy whose original
//! nobody touched (`crates/cmdr-operation-log/DETAILS.md` § "A copy's original must still be
//! there"). Each cell runs a real copy through the engine its route takes, the real
//! journal, and the real gate; the planner's own edges are in
//! `rollback/planner_tests/copy_original_tests.rs`.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::volume::{BackendKind, InMemoryVolume, Volume};
use cmdr_local::LocalVolume;
use cmdr_operation_log::rollback::{RollbackReport, execute_rollback, rollback_operation};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OpKind, OperationId, SkipReason};

use super::event_sinks::CollectorEventSink;
use super::journal;
use super::transfer::copy::copy_files_with_progress_inner;
use super::transfer::volume::copy_volumes_with_progress;
use super::types::{VolumeCopyConfig, WriteOperationConfig};
use crate::host::testing::FakeVolumes;
use crate::rollback::Reversal;
use crate::testing::{TestOperationLog, TestOperations, app_path_of};

/// When the originals were last saved: well in the past, like any file not saved the minute
/// it's copied.
const SAVED: u64 = 1_500_000_001;
/// When the object store says they were uploaded, which is all its listing tells.
const UPLOADED: u64 = SAVED + 3 * 86_400;

/// Where a copy runs from and to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    /// Both ends on the disk: the native engine.
    Local,
    ToServer,
    FromServer,
    /// Off a store whose listing dates a file by its upload while a stat answers its own date.
    OffS3,
    /// Within one server, which copies for itself, so no stream tells the original's date.
    OnServer,
}

const ROUTES: [Route; 5] = [
    Route::Local,
    Route::ToServer,
    Route::FromServer,
    Route::OffS3,
    Route::OnServer,
];

/// How many selected items a copy starts with, which picks the volume engine's driver: up to
/// two run one after another, three or more at once.
const FEW: [&str; 2] = ["album", "loose.txt"];
const MANY: [&str; 4] = ["album", "loose.txt", "second.txt", "third.txt"];

/// One end of a copy.
enum End {
    Disk(tempfile::TempDir),
    /// A server, and the folder on it this end is.
    Server(Arc<InMemoryVolume>, &'static str),
}

impl End {
    fn at(&self, name: &str) -> AppPathBuf {
        match self {
            End::Disk(dir) => app_path_of(&dir.path().join(name)),
            End::Server(_, folder) => AppPath::from_normalized(&format!("{folder}/{name}"))
                .expect("a canonical path")
                .to_owned(),
        }
    }

    fn volume(&self) -> Arc<dyn Volume> {
        match self {
            End::Disk(dir) => Arc::new(LocalVolume::local_folder(
                "Disk",
                dir.path().to_path_buf(),
                crate::host::testing::pane_order_host(),
            )),
            End::Server(volume, _) => Arc::clone(volume) as Arc<dyn Volume>,
        }
    }

    /// Saves `bytes` as `name`, dated `modified`.
    async fn save(&self, name: &str, bytes: &[u8], modified: u64) {
        match self {
            End::Disk(dir) => {
                let path = dir.path().join(name);
                std::fs::create_dir_all(path.parent().expect("a parent")).expect("mk parents");
                std::fs::write(&path, bytes).expect("save");
                std::fs::File::options()
                    .write(true)
                    .open(&path)
                    .expect("open to date")
                    .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(modified))
                    .expect("date");
            }
            End::Server(volume, _) => {
                let path = self.at(name);
                volume
                    .create_directory_all(path.parent().expect("a parent"))
                    .await
                    .expect("mk parents");
                if volume.exists(&path).await {
                    volume.delete(&path).await.expect("clear the old version");
                }
                volume.create_file(&path, bytes).await.expect("save");
                volume.set_modified_at(path.as_app_path(), Some(modified));
            }
        }
    }

    async fn holds(&self, name: &str) -> bool {
        self.volume().exists(&self.at(name)).await
    }
}

/// A finished copy of some files, ready to undo.
struct Copied {
    engine: TestOperations,
    log: TestOperationLog,
    vm: FakeVolumes,
    from: End,
    to: End,
    files: Vec<String>,
}

impl Copied {
    /// Copies `selected` over `route`: `album` holds `inner.db`, the rest are files.
    async fn over(route: Route, selected: &[&str]) -> Self {
        Self::over_prepared(route, selected, |_| {}).await
    }

    /// [`Self::over`] with `prepare` run once the originals are saved.
    async fn over_prepared(route: Route, selected: &[&str], prepare: impl FnOnce(&Self)) -> Self {
        let log = TestOperationLog::new("copy-original-undo");
        let engine = TestOperations::journaling_into(&log);
        let disk = || End::Disk(tempfile::tempdir().expect("tempdir"));
        let roomy = |volume: InMemoryVolume| Arc::new(volume.with_space_info(1_000_000, 900_000));
        let server = |volume: InMemoryVolume| End::Server(roomy(volume), "");
        let (from, to) = match route {
            Route::Local => (disk(), disk()),
            Route::ToServer => (disk(), server(InMemoryVolume::new("NAS"))),
            Route::FromServer => (server(InMemoryVolume::new("NAS")), disk()),
            Route::OffS3 => (
                server(
                    InMemoryVolume::new("Bucket")
                        .with_backend_kind(BackendKind::S3)
                        .with_listing_upload_time(UPLOADED),
                ),
                disk(),
            ),
            Route::OnServer => {
                let nas = roomy(InMemoryVolume::new("NAS").with_copy_within());
                (End::Server(Arc::clone(&nas), "/from"), End::Server(nas, "/to"))
            }
        };
        let files: Vec<String> = selected
            .iter()
            .map(|name| {
                if *name == "album" {
                    "album/inner.db".to_string()
                } else {
                    (*name).to_string()
                }
            })
            .collect();
        for file in &files {
            from.save(file, b"version 1", SAVED).await;
        }
        let vm = FakeVolumes::default();
        let copied = Copied {
            engine,
            log,
            vm,
            from,
            to,
            files,
        };
        prepare(&copied);
        copied.run(route, selected).await;
        copied
    }

    async fn run(&self, route: Route, selected: &[&str]) {
        let op_id = OperationId::from_wire("op");
        let state = Arc::new(
            self.engine
                .new_operation_state(Duration::ZERO)
                .with_journal_volumes("from".into(), "to".into()),
        );
        if let (Route::Local, End::Disk(from), End::Disk(to)) = (route, &self.from, &self.to) {
            self.vm.register("root", crate::host::testing::scratch_disk_root());
            journal::open_local_op(state.scope(), &op_id, OpKind::Copy, Initiator::User, 1, Some("root"));
            let sources: Vec<_> = selected.iter().map(|name| from.path().join(name)).collect();
            copy_files_with_progress_inner(
                &CollectorEventSink::new(),
                "op",
                &state,
                &sources,
                to.path(),
                &WriteOperationConfig::default(),
            )
            .expect("the copy ran");
        } else {
            self.vm.register("from", self.from.volume());
            self.vm.register("to", self.to.volume());
            journal::open_volume_op(
                state.scope(),
                &op_id,
                OpKind::Copy,
                Initiator::User,
                "from",
                Some("to"),
                selected.len() as u64,
            );
            let sources: Vec<AppPathBuf> = selected.iter().map(|name| self.from.at(name)).collect();
            let into = match &self.to {
                End::Disk(dir) => app_path_of(dir.path()),
                End::Server(volume, folder) => {
                    let into = app_path_of(Path::new(if folder.is_empty() { "/" } else { folder }));
                    volume.create_directory_all(&into).await.expect("mk the destination");
                    into
                }
            };
            copy_volumes_with_progress(
                Arc::new(CollectorEventSink::new()),
                "op",
                &state,
                self.from.volume(),
                &sources,
                self.to.volume(),
                &into,
                &VolumeCopyConfig::default(),
            )
            .await
            .expect("the copy ran");
        }
        journal::finalize_op_recorded(state.scope(), OpKind::Copy, ExecutionStatus::Done, &state.endings);
        for file in &self.files {
            assert!(self.to.holds(file).await, "{file} landed");
        }
    }

    /// Makes the copy's rows what an app from before schema v9 wrote: nothing of the
    /// original's own date.
    fn age_the_rows(&self) {
        self.log.writer().flush_blocking().expect("flush");
        let conn = cmdr_fs::sqlite_util::open(self.log.db()).expect("open the journal");
        let aged = conn
            .execute(
                "UPDATE operation_items SET source_mtime = NULL WHERE source_mtime IS NOT NULL",
                [],
            )
            .expect("age the rows");
        assert_eq!(
            aged,
            self.files.len(),
            "every copied file's row said its original's date"
        );
    }

    async fn undo(&self) -> RollbackReport {
        let writer = self.log.writer();
        let plan = rollback_operation(&self.vm, writer, &OperationId::from_wire("op"), |_plan| Ok(()))
            .expect("the copy can be undone");
        let reversal = Reversal::on(&self.engine, "copy-original-undo");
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

    async fn assert_every_copy_stays(&self, report: &RollbackReport, reason: SkipReason, what: &str) {
        for file in &self.files {
            assert!(
                self.to.holds(file).await,
                "{what}: {file} is the only copy left: {report:?}"
            );
        }
        let count = report
            .skips
            .iter()
            .find(|skip| skip.reason == reason)
            .map(|skip| skip.count);
        assert_eq!(count, Some(self.files.len() as u64), "{what}: {report:?}");
    }

    async fn assert_every_copy_goes(&self, report: &RollbackReport, what: &str) {
        assert_eq!(report.skipped, 0, "{what}: {report:?}");
        for file in &self.files {
            assert!(!self.to.holds(file).await, "{what}: {file} is undone");
            assert!(self.from.holds(file).await, "{what}: {file} still has its original");
        }
    }
}

/// #2222: a changed digit in a config file, a database, a disk image. The copy holds the
/// only bytes left from before the edit.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_copy_keeps_it_when_the_original_was_edited_at_the_same_size() {
    for route in ROUTES {
        for selected in [&FEW[..], &MANY[..]] {
            let what = format!("{route:?}, {} selected", selected.len());
            let copied = Copied::over(route, selected).await;
            for file in &copied.files {
                copied.from.save(file, b"version 2", SAVED + 60).await;
            }

            let report = copied.undo().await;

            copied
                .assert_every_copy_stays(&report, SkipReason::OriginalGone, &what)
                .await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_copy_removes_it_when_nobody_touched_the_original() {
    for route in ROUTES {
        for selected in [&FEW[..], &MANY[..]] {
            let what = format!("{route:?}, {} selected", selected.len());
            let copied = Copied::over(route, selected).await;

            let report = copied.undo().await;

            copied.assert_every_copy_goes(&report, &what).await;
        }
    }
}

/// A server that dates nothing (or stops doing so) can't show an edit, so nothing proves the
/// copy redundant and it stays: a same-size edit there would be lost with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_copy_of_an_original_with_no_date_keeps_it() {
    let undated = |copied: &Copied| {
        let End::Server(server, _) = &copied.from else {
            panic!("copied from a server")
        };
        for file in &copied.files {
            server.set_modified_at(copied.from.at(file).as_app_path(), None);
        }
    };
    let copied = Copied::over_prepared(Route::FromServer, &FEW, undated).await;
    for file in &copied.files {
        copied.from.save(file, b"version 2", SAVED + 60).await;
    }
    undated(&copied);
    let report = copied.undo().await;
    copied
        .assert_every_copy_stays(&report, SkipReason::UnverifiablePrecondition, "never dated")
        .await;

    let copied = Copied::over_prepared(Route::FromServer, &FEW, undated).await;
    for file in &copied.files {
        copied.from.save(file, b"a longer version", SAVED + 60).await;
    }
    let report = copied.undo().await;
    copied
        .assert_every_copy_stays(&report, SkipReason::OriginalGone, "never dated, another size")
        .await;

    let copied = Copied::over(Route::FromServer, &FEW).await;
    undated(&copied);
    let report = copied.undo().await;
    copied
        .assert_every_copy_stays(&report, SkipReason::UnverifiablePrecondition, "dated then, not now")
        .await;
}

/// A row from before schema v9 with both ends on the disk: its one date is the original's, so
/// it catches the edit too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_an_older_local_copy_checks_the_originals_date() {
    let copied = Copied::over(Route::Local, &FEW).await;
    copied.age_the_rows();
    let report = copied.undo().await;
    copied.assert_every_copy_goes(&report, "nobody touched it").await;

    let copied = Copied::over(Route::Local, &FEW).await;
    copied.age_the_rows();
    for file in &copied.files {
        copied.from.save(file, b"version 2", SAVED + 60).await;
    }
    let report = copied.undo().await;
    copied
        .assert_every_copy_stays(&report, SkipReason::OriginalGone, "edited at the same size")
        .await;
}

/// Any other row from before schema v9 dates only the copy, which its original needn't match:
/// its size counts, and a date from before the copy started, or no older copy to or from a
/// server could be undone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_an_older_copy_to_or_from_a_server_goes_by_the_originals_size() {
    for route in [Route::ToServer, Route::FromServer, Route::OffS3, Route::OnServer] {
        let what = format!("{route:?}");
        let copied = Copied::over(route, &FEW).await;
        copied.age_the_rows();
        // Dated away from its copy, so a check that took the row's date for it would keep it.
        for file in &copied.files {
            copied.from.save(file, b"version 1", SAVED + 60).await;
        }
        let report = copied.undo().await;
        copied.assert_every_copy_goes(&report, &what).await;

        let copied = Copied::over(route, &FEW).await;
        copied.age_the_rows();
        for file in &copied.files {
            copied.from.save(file, b"a longer version", SAVED + 60).await;
        }
        let report = copied.undo().await;
        copied
            .assert_every_copy_stays(&report, SkipReason::OriginalGone, &what)
            .await;
    }
}

/// A row that never dated its original still knows when it was copied: an original saved after
/// that isn't what was copied, whatever its size.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_an_older_copy_keeps_it_when_the_original_was_saved_after_the_copy() {
    for route in [Route::ToServer, Route::FromServer, Route::OffS3, Route::OnServer] {
        let copied = Copied::over(route, &FEW).await;
        copied.age_the_rows();
        for file in &copied.files {
            copied.from.save(file, b"version 2", an_hour_from_now()).await;
        }
        let report = copied.undo().await;
        copied
            .assert_every_copy_stays(&report, SkipReason::OriginalGone, &format!("{route:?}"))
            .await;
    }
}

/// An hour after any copy a test runs, in Unix seconds.
fn an_hour_from_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("after 1970")
        .as_secs()
        + 3_600
}

/// The ordinary way to move a big folder to another drive: copy it, delete it, and link its old
/// place to the copy. The "original" is then the copy itself, so its size and date match, and
/// deleting it deletes the only bytes there are.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_copy_keeps_it_when_the_originals_folder_is_now_a_link_to_it() {
    let copied = Copied::over(Route::Local, &["album"]).await;
    let (End::Disk(from), End::Disk(to)) = (&copied.from, &copied.to) else {
        panic!("a local copy")
    };
    let album = from.path().join("album");
    std::fs::remove_dir_all(&album).expect("delete the original");
    std::os::unix::fs::symlink(to.path().join("album"), &album).expect("link it to the copy");
    date_link(&album, "203001010000");

    let report = copied.undo().await;

    copied
        .assert_every_copy_stays(&report, SkipReason::OriginalGone, "linked to the copy")
        .await;
}

/// Plenty of folders are reached through a link that was there all along (a home folder on
/// another drive, a cloud folder): copies out of those still undo.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_copy_removes_it_when_the_originals_folder_was_a_link_all_along() {
    let elsewhere = tempfile::tempdir().expect("tempdir");
    let copied = Copied::over_prepared(Route::Local, &["album"], |copied| {
        let End::Disk(from) = &copied.from else {
            panic!("a local copy")
        };
        // The folder above the selected one, so the copy itself carries no link.
        let real = elsewhere.path().join("real");
        std::fs::rename(from.path(), &real).expect("move the drive's folder away");
        std::os::unix::fs::symlink(&real, from.path()).expect("link to it");
        date_link(from.path(), "202001010000");
    })
    .await;

    let report = copied.undo().await;

    copied.assert_every_copy_goes(&report, "an old link").await;
}

/// Dates the link at `link` itself, `at` as `touch -t` takes it.
#[cfg(unix)]
fn date_link(link: &Path, at: &str) {
    let touched = std::process::Command::new("touch")
        .args(["-h", "-t", at])
        .arg(link)
        .status()
        .expect("touch runs");
    assert!(touched.success(), "the link itself is dated");
}
