//! What the extract suites share: archives on a real disk, each served by a volume of its
//! own the way the app routes one, and `out/` to extract into.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use cmdr_archive::{ArchiveFormat, ArchiveVolume, format_for_name};
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, test_volume_id, wait_until_async};
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{RoutedKind, Volume};
use cmdr_local::LocalPosixVolume;
use cmdr_operation_log::rollback::{execute_rollback, rollback_operation};
use cmdr_operation_log::types::{Initiator, OperationId};
use tokio::sync::oneshot;

use crate::event_sinks::{CollectorEventSink, OperationEventSink, SinkDecorator};
use crate::manager::{DeferredStart, ManagedTaskGuard, OperationDescriptor};
use crate::rollback::Reversal;
use crate::testing::{TestOperationLog, TestOperations, app_path_of};
use crate::types::{
    ArchiveExamination, ExtractLanding, OperationSummaryText, RollbackSupport, VolumeCopyConfig, WriteCompleteEvent,
    WriteErrorEvent, WriteOperationError, WriteOperationType,
};

pub(super) const WITHIN: Duration = Duration::from_secs(20);

/// The one drive every path here is on.
pub(super) const DISK: &str = "disk";

pub(super) struct Scene {
    pub(super) dir: TestDir,
    pub(super) engine: TestOperations,
    pub(super) disk: Arc<dyn Volume>,
}

impl Scene {
    pub(super) fn new() -> Self {
        Self::on(TestOperations::new())
    }

    pub(super) fn journaling_into(log: &TestOperationLog) -> Self {
        Self::on(TestOperations::journaling_into(log))
    }

    /// One that lists a damaged entry and goes on.
    pub(super) fn carrying_on() -> Self {
        Self::on(TestOperations::with(|engine| engine.carrying_on_past_failures()))
    }

    fn on(engine: TestOperations) -> Self {
        let dir = TestDir::new("extract");
        std::fs::create_dir(dir.join("out")).expect("a folder");
        let disk: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
            "Disk",
            dir.to_path_buf(),
            crate::host::testing::pane_order_host(),
        ));
        engine.volumes().register(&test_volume_id(DISK), Arc::clone(&disk));
        Self { dir, engine, disk }
    }

    /// Writes an archive at `path`, and serves its contents as the app does.
    pub(super) fn archive(&self, path: &str, bytes: &[u8]) -> Arc<ArchiveVolume> {
        self.archive_tuned(path, bytes, |volume| volume)
    }

    /// [`Self::archive`] whose name says nothing about the format its first bytes gave away.
    pub(super) fn archive_named_otherwise(&self, path: &str, bytes: &[u8], format: ArchiveFormat) {
        self.serve(path, bytes, format, |volume| volume);
    }

    pub(super) fn archive_tuned(
        &self,
        path: &str,
        bytes: &[u8],
        tune: impl FnOnce(ArchiveVolume) -> ArchiveVolume,
    ) -> Arc<ArchiveVolume> {
        self.serve(path, bytes, format_for_name(path).expect("a known name"), tune)
    }

    fn serve(
        &self,
        path: &str,
        bytes: &[u8],
        format: ArchiveFormat,
        tune: impl FnOnce(ArchiveVolume) -> ArchiveVolume,
    ) -> Arc<ArchiveVolume> {
        let file = self.dir.join(path);
        std::fs::create_dir_all(file.parent().expect("a parent")).expect("a folder");
        std::fs::write(&file, bytes).expect("write the archive");
        let at = app_path_of(&file);
        let volume = tune(ArchiveVolume::new_at(
            Arc::clone(&self.disk),
            at.clone(),
            format,
            VolumeHost::detached(),
        ));
        let volume = Arc::new(volume);
        (self.engine.volumes()).route(&at, RoutedKind::Archive, Arc::clone(&volume) as Arc<dyn Volume>);
        volume
    }

    pub(super) fn path(&self, path: &str) -> AppPathBuf {
        app_path_of(&self.dir.join(path))
    }

    pub(super) fn out(&self, path: &str) -> PathBuf {
        self.dir.join("out").join(path)
    }

    /// Everything in `out/`, sorted: a file with its text, a folder with a `/` after it, a link
    /// with where it leads.
    pub(super) fn landed(&self) -> Vec<String> {
        let mut found = Vec::new();
        let mut folders = vec![self.out("")];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).expect("list").flatten() {
                let path = entry.path();
                let shown = path.strip_prefix(self.out("")).expect("in out").display().to_string();
                let kind = entry.file_type().expect("a kind");
                if kind.is_symlink() {
                    let target = std::fs::read_link(&path).expect("a target");
                    found.push(format!("{shown} -> {}", target.display()));
                } else if kind.is_dir() {
                    found.push(format!("{shown}/"));
                    folders.push(path);
                } else {
                    let text = std::fs::read(&path).expect("read");
                    found.push(format!("{shown}: {}", String::from_utf8_lossy(&text)));
                }
            }
        }
        found.sort();
        found
    }

    pub(super) async fn start(
        &self,
        archive: &str,
        landing: ExtractLanding,
        config: VolumeCopyConfig,
        events: &Arc<CollectorEventSink>,
    ) -> Result<OperationId, WriteOperationError> {
        let out = self.dir.join("out").display().to_string();
        self.start_onto(DISK, out, archive, landing, config, events).await
    }

    /// [`Self::start`] into `folder` on the drive registered as `drive`.
    pub(super) async fn start_onto(
        &self,
        drive: &str,
        folder: String,
        archive: &str,
        landing: ExtractLanding,
        config: VolumeCopyConfig,
        events: &Arc<CollectorEventSink>,
    ) -> Result<OperationId, WriteOperationError> {
        self.engine
            .start_extract(
                Arc::new(KeepsFailures {
                    engine: self.engine.clone(),
                    inner: Arc::clone(events),
                }),
                test_volume_id(DISK),
                self.path(archive),
                test_volume_id(drive),
                folder,
                landing,
                config,
                Initiator::User,
            )
            .await
            .map(|started| OperationId::from_wire(started.operation_id))
    }

    /// Starts an extract into `out/` and waits for its end.
    pub(super) async fn extract(&self, archive: &str, landing: ExtractLanding) -> Arc<CollectorEventSink> {
        let events = Arc::new(CollectorEventSink::new());
        self.start(archive, landing, VolumeCopyConfig::default(), &events)
            .await
            .expect("the extract starts");
        settled(&events).await;
        events
    }

    pub(super) async fn examine(&self, archive: &str) -> ArchiveExamination {
        self.engine
            .examine_archive(&test_volume_id(DISK), self.path(archive))
            .await
    }

    /// Undoes `operation`, and answers how many items it left.
    pub(super) async fn undo(&self, log: &TestOperationLog, operation: &OperationId) -> u64 {
        let volumes = &**self.engine.volumes();
        let plan = rollback_operation(volumes, log.writer(), operation, |_| Ok(())).expect("it can be undone");
        let reversal = Reversal::on(&self.engine, "extract-test");
        let (writer, inverse) = (log.writer(), &plan.inverse_op_id);
        let runner = reversal.runner();
        let report = execute_rollback(volumes, writer, &plan.original, inverse, Initiator::User, runner).await;
        report.skipped
    }

    /// Holds the disk with a placeholder operation until the returned sender fires, so what
    /// starts meanwhile waits in the queue.
    pub(super) async fn hold_the_disk(&self) -> oneshot::Sender<()> {
        let id = OperationId::from_wire("lane-holder");
        let (started_tx, started_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel::<()>();
        let descriptor = OperationDescriptor {
            footprint: crate::manager::Footprint::nothing(),
            operation_id: id.clone(),
            operation_type: WriteOperationType::Copy,
            lanes: vec![self.disk.lane_key()],
            volume_ids: vec![],
            summary: OperationSummaryText::default(),
            rollback_support: RollbackSupport::Supported,
            preview_id: None,
            reverses: None,
        };
        let deferred: DeferredStart = Box::new(move |ops: crate::Operations| {
            Box::pin(async move {
                let guard = ManagedTaskGuard::new(ops.manager(), id.clone());
                let _ = started_tx.send(());
                let _ = release_rx.await;
                guard.disarm();
                ops.manager().on_settled(&id);
            })
        });
        let state = self.engine.new_state();
        self.engine.manager().spawn_managed(descriptor, state, deferred);
        started_rx.await.expect("the placeholder holds the disk");
        release_tx
    }
}

/// Files a failure, or an extract that left files behind, as a queue row with its Retry, as the app's sink does.
struct KeepsFailures {
    engine: crate::Operations,
    inner: Arc<CollectorEventSink>,
}

impl SinkDecorator for KeepsFailures {
    fn inner(&self) -> &dyn OperationEventSink {
        &*self.inner
    }
    fn emit_complete(&self, event: WriteCompleteEvent) {
        self.engine.retain_unfinished(
            &OperationId::from_wire(event.operation_id.as_str()),
            event.operation_type,
            None,
            event.not_transferred.as_ref(),
        );
        self.inner.emit_complete(event);
    }
    fn emit_error(&self, event: WriteErrorEvent) {
        self.engine.retain_unfinished(
            &OperationId::from_wire(event.operation_id.as_str()),
            event.operation_type,
            Some(&event.error),
            event.not_transferred.as_ref(),
        );
        self.inner.emit_error(event);
    }
}

pub(super) async fn settled(events: &CollectorEventSink) {
    wait_until_async(WITHIN, "the extract settles", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
}

/// The refusal an extract ended with.
pub(super) fn refusal(events: &CollectorEventSink) -> WriteOperationError {
    let errors = events.errors.lock_ignore_poison();
    let [only] = errors.as_slice() else {
        panic!("one refusal, got {errors:?}");
    };
    only.error.clone()
}
