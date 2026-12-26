//! A rig for the Change attributes cells: an engine journaling into its own opened log, an
//! in-memory volume behind a wrapper that can enforce folder access the way a POSIX kernel
//! does for a non-root owner, list links as folders (Samba, #613), swap an item between the
//! scan and its write, and hold a write until the test lets it go.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::metadata::{AttributeChange, AttributeRefusal, AttributeState, AttributeWriteError, BitChange};
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::{BackendKind, InMemoryVolume, ListingProgress, Volume, VolumeError};
use cmdr_operation_log::store::{
    OperationItemRow, OperationRow, open_read_connection, read_operation, read_operation_items, reconstruct_dir_path,
};
use cmdr_operation_log::types::{Initiator, OperationId};
use tokio_util::sync::CancellationToken;

use super::{AttributesConfig, AttributesInside};
use crate::UndoReport;
use crate::event_sinks::CollectorEventSink;
use crate::testing::{TestOperationLog, TestOperations};
use crate::types::{WriteCompleteEvent, WriteOperationError};

pub(super) const WAIT: Duration = Duration::from_secs(10);

/// The volume id every cell registers its volume under.
pub(super) const VOLUME_ID: &str = "v";

pub(super) fn app(path: &str) -> AppPathBuf {
    AppPath::from_normalized(path).expect("a canonical path").to_owned()
}

/// A change touching only the mode bits `bits`, all set to `to`.
pub(super) fn mode_change(bits: u32, to: BitChange) -> AttributeChange {
    AttributeChange::NONE.with_mode(bits, to)
}

pub(super) fn config(change: AttributeChange, inside: Option<AttributesInside>) -> AttributesConfig {
    AttributesConfig {
        change,
        inside,
        progress_interval_ms: 0,
    }
}

/// Where in a write a [`Gate`] holds it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Held {
    BeforeItLands,
    OnceItLanded,
}

/// A write held until the test lets it go: the `after`-th write (1-based) waits.
struct Gate {
    after: usize,
    held: Held,
    reached: AtomicBool,
    released: tokio::sync::Notify,
}

/// `InMemoryVolume` with the knobs a walk's hostile cases need. Each is off until asked.
pub(super) struct TestVolume {
    pub(super) inner: Arc<InMemoryVolume>,
    /// An item is reachable only while every folder above it grants its owner `x`, and a
    /// folder lists only with `r` and `x`: what a POSIX kernel enforces for a non-root owner.
    /// Without it, any order "works" in the store.
    access_checked: bool,
    /// Lists a link as what it points at, a folder, the way Samba does (#613).
    hides_links: bool,
    gate: Mutex<Option<Arc<Gate>>>,
    /// After listing the folder (first), replace the file (second) with a new node.
    swap: Mutex<Option<(AppPathBuf, AppPathBuf)>>,
    writes: AtomicUsize,
    /// The paths written, in order.
    pub(super) written: Mutex<Vec<String>>,
}

impl TestVolume {
    pub(super) fn new(inner: Arc<InMemoryVolume>) -> Self {
        Self {
            inner,
            access_checked: false,
            hides_links: false,
            gate: Mutex::new(None),
            swap: Mutex::new(None),
            writes: AtomicUsize::new(0),
            written: Mutex::new(Vec::new()),
        }
    }

    pub(super) fn access_checked(mut self) -> Self {
        self.access_checked = true;
        self
    }

    pub(super) fn hiding_links(mut self) -> Self {
        self.hides_links = true;
        self
    }

    pub(super) fn swap_after_listing(&self, folder: &str, file: &str) {
        *self.swap.lock_ignore_poison() = Some((app(folder), app(file)));
    }

    async fn mode_of(&self, path: &AppPath) -> Result<u32, VolumeError> {
        Ok(self.inner.read_attributes(path).await?.mode.unwrap_or(0))
    }

    fn denied(path: &AppPath) -> VolumeError {
        VolumeError::PermissionDenied {
            path: path.wire().into_owned(),
            raw_os_error: cmdr_fs::os_error::OsErrorClass::AccessDenied.host_code(),
        }
    }

    async fn reachable(&self, path: &AppPath) -> Result<(), VolumeError> {
        if !self.access_checked {
            return Ok(());
        }
        let mut folder = path.parent();
        while let Some(dir) = folder {
            if dir.is_root() {
                break;
            }
            if self.mode_of(dir).await? & 0o100 == 0 {
                return Err(Self::denied(path));
            }
            folder = dir.parent();
        }
        Ok(())
    }

    async fn listable(&self, path: &AppPath) -> Result<(), VolumeError> {
        self.reachable(path).await?;
        if self.access_checked && !path.is_root() && self.mode_of(path).await? & 0o500 != 0o500 {
            return Err(Self::denied(path));
        }
        Ok(())
    }

    async fn listed(&self, path: &AppPath) -> Result<Vec<FileEntry>, VolumeError> {
        self.listable(path).await?;
        let mut entries = self.inner.list_directory(path, None).await?;
        for entry in &mut entries {
            // Each row names its node, as a local listing does (the store's own rows don't).
            let child = crate::transfer::volume::listed_path(entry)?.into_owned();
            entry.inode = self
                .inner
                .read_attributes(&child)
                .await?
                .identity
                .and_then(|id| id.node_u64());
            if self.hides_links && entry.is_symlink {
                entry.is_symlink = false;
                entry.is_directory = true;
            }
        }
        let swap = self.swap.lock_ignore_poison().take();
        match swap {
            Some((folder, file)) if *folder == *path => {
                self.inner.delete(&file).await?;
                self.inner.create_file(&file, b"swapped in").await?;
            }
            other => *self.swap.lock_ignore_poison() = other,
        }
        Ok(entries)
    }

    /// Holds the `after`-th write until [`Self::release`].
    pub(super) fn hold_write(&self, after: usize) {
        self.hold(after, Held::BeforeItLands);
    }

    /// Holds the `after`-th write until [`Self::release`], once it landed and before the walk
    /// hears of it.
    pub(super) fn hold_landed_write(&self, after: usize) {
        self.hold(after, Held::OnceItLanded);
    }

    fn hold(&self, after: usize, held: Held) {
        *self.gate.lock_ignore_poison() = Some(Arc::new(Gate {
            after,
            held,
            reached: AtomicBool::new(false),
            released: tokio::sync::Notify::new(),
        }));
    }

    /// Waits until the held write is waiting.
    pub(super) async fn write_held(&self) {
        wait_until_async(WAIT, "the held write", || {
            self.gate
                .lock_ignore_poison()
                .as_ref()
                .is_some_and(|gate| gate.reached.load(Ordering::Acquire))
        })
        .await;
    }

    pub(super) fn release(&self) {
        if let Some(gate) = self.gate.lock_ignore_poison().take() {
            gate.released.notify_one();
        }
    }

    /// Waits here if a gate holds write `nth` at this point of it.
    async fn wait_at(&self, nth: usize, held: Held) {
        let gate = self.gate.lock_ignore_poison().clone();
        if let Some(gate) = gate.filter(|gate| gate.after == nth && gate.held == held) {
            let released = gate.released.notified();
            gate.reached.store(true, Ordering::Release);
            released.await;
        }
    }

    pub(super) fn writes(&self) -> usize {
        self.writes.load(Ordering::Acquire)
    }
}

crate::forward_volume_methods!(impl Volume for TestVolume, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn backend_kind(&self) -> BackendKind {
        if self.hides_links { BackendKind::Smb } else { self.inner.backend_kind() }
    }

    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        _on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(self.listed(path))
    }

    fn list_directory_with_cancel<'a>(
        &'a self,
        path: &'a AppPath,
        _on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
        _cancel: Option<&'a CancellationToken>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(self.listed(path))
    }

    fn read_attributes<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<AttributeState, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            self.reachable(path).await?;
            self.inner.read_attributes(path).await
        })
    }

    fn write_attributes<'a>(
        &'a self,
        path: &'a AppPath,
        target: &'a AttributeState,
    ) -> Pin<Box<dyn Future<Output = Result<AttributeState, AttributeWriteError>> + Send + 'a>> {
        Box::pin(async move {
            let nth = self.writes.fetch_add(1, Ordering::AcqRel) + 1;
            self.wait_at(nth, Held::BeforeItLands).await;
            self.reachable(path)
                .await
                .map_err(|e| AttributeWriteError::untouched(AttributeRefusal::Volume(e)))?;
            self.written.lock_ignore_poison().push(path.wire().into_owned());
            let landed = self.inner.write_attributes(path, target).await;
            self.wait_at(nth, Held::OnceItLanded).await;
            landed
        })
    }
});

/// The in-memory store every rig starts from: one that holds links.
pub(super) fn store() -> InMemoryVolume {
    InMemoryVolume::new("V").with_links()
}

/// An engine journaling into its own opened log, one [`TestVolume`] registered as `v`.
pub(super) struct Rig {
    pub(super) engine: TestOperations,
    pub(super) log: TestOperationLog,
    pub(super) store: Arc<InMemoryVolume>,
    pub(super) volume: Arc<TestVolume>,
}

impl Rig {
    pub(super) fn new() -> Self {
        Self::over(store(), |volume| volume)
    }

    /// Folder access enforced ([`TestVolume::access_checked`]).
    pub(super) fn access_checked() -> Self {
        Self::over(store(), TestVolume::access_checked)
    }

    pub(super) fn over(store: InMemoryVolume, wrap: impl FnOnce(TestVolume) -> TestVolume) -> Self {
        let log = TestOperationLog::opened("attributes");
        let engine = TestOperations::journaling_into(&log);
        let store = Arc::new(store);
        let volume = Arc::new(wrap(TestVolume::new(Arc::clone(&store))));
        engine
            .volumes()
            .register(VOLUME_ID, Arc::clone(&volume) as Arc<dyn Volume>);
        Self {
            engine,
            log,
            store,
            volume,
        }
    }

    /// The next launch after a crash right now: the history as the database has it, over the same
    /// volume. The write a gate holds here never comes back.
    pub(super) fn relaunched_after_a_crash(&self) -> Self {
        let log = self.log.after_a_crash("attributes-relaunched");
        let engine = TestOperations::journaling_into(&log);
        engine
            .volumes()
            .register(VOLUME_ID, Arc::clone(&self.volume) as Arc<dyn Volume>);
        Self {
            engine,
            log,
            store: Arc::clone(&self.store),
            volume: Arc::clone(&self.volume),
        }
    }

    pub(super) async fn dir(&self, path: &str, mode: u32) {
        self.store.create_directory(&app(path)).await.expect("a folder");
        self.set_mode(path, mode).await;
    }

    pub(super) async fn file(&self, path: &str, mode: u32) {
        self.store.create_file(&app(path), b"x").await.expect("a file");
        self.set_mode(path, mode).await;
    }

    /// A file at its store's default mode: where nothing can change, not even a fixture's.
    pub(super) async fn file_as_made(&self, path: &str) {
        self.store.create_file(&app(path), b"x").await.expect("a file");
    }

    pub(super) async fn set_mode(&self, path: &str, mode: u32) {
        let current = self.store.read_attributes(&app(path)).await.expect("readable");
        let mut target = current;
        target.mode = Some(mode);
        self.store.write_attributes(&app(path), &target).await.expect("lands");
    }

    pub(super) async fn mode(&self, path: &str) -> u32 {
        self.store
            .read_attributes(&app(path))
            .await
            .expect("readable")
            .mode
            .expect("a mode")
    }

    /// Starts the change on `sources` without waiting.
    pub(super) async fn start(
        &self,
        sources: &[&str],
        config: AttributesConfig,
    ) -> Result<(Arc<CollectorEventSink>, OperationId), WriteOperationError> {
        let events = Arc::new(CollectorEventSink::new());
        let started = self
            .engine
            .start_change_attributes(
                Arc::clone(&events) as _,
                VOLUME_ID.to_string(),
                sources.iter().map(|source| app(source)).collect(),
                config,
                Initiator::User,
            )
            .await?;
        Ok((events, OperationId::from_wire(&started.operation_id)))
    }

    /// Runs the change on `sources` to its settle.
    pub(super) async fn run(&self, sources: &[&str], config: AttributesConfig) -> Ran {
        let (events, id) = self.start(sources, config).await.expect("the change starts");
        settled(&events).await;
        Ran { events, id }
    }

    /// The operation's journal rows, in `seq` order.
    pub(super) fn rows(&self, id: &OperationId) -> Vec<OperationItemRow> {
        self.log.writer().flush_blocking().expect("the journal flushes");
        let conn = open_read_connection(self.log.db()).expect("read conn");
        read_operation_items(&conn, id.as_str(), 10_000).expect("rows")
    }

    /// What the history says of `id`.
    pub(super) fn op_row(&self, id: &OperationId) -> OperationRow {
        self.log.writer().flush_blocking().expect("the journal flushes");
        let conn = open_read_connection(self.log.db()).expect("read conn");
        read_operation(&conn, id.as_str()).expect("read").expect("a row")
    }

    /// Each row as `(path, mode before, mode after)`, in `seq` order.
    pub(super) fn mode_rows(&self, id: &OperationId) -> Vec<(String, u32, u32)> {
        let rows = self.rows(id);
        let conn = open_read_connection(self.log.db()).expect("read conn");
        rows.into_iter()
            .map(|row| {
                let change = row.attributes.expect("an attributes row");
                let dir = reconstruct_dir_path(&conn, row.source_dir_id).expect("a folder");
                let path = format!("{}/{}", dir.trim_end_matches('/'), row.source_name);
                (
                    path,
                    change.before.mode.expect("a mode"),
                    change.after.mode.expect("a mode"),
                )
            })
            .collect()
    }

    pub(super) async fn undo(&self, id: &OperationId) -> UndoReport {
        self.log.writer().flush_blocking().expect("the journal flushes");
        let events = Arc::new(CollectorEventSink::new());
        self.engine
            .undo_operations(std::slice::from_ref(id), Initiator::User, events as _)
            .await
    }
}

/// One settled run.
pub(super) struct Ran {
    pub(super) events: Arc<CollectorEventSink>,
    pub(super) id: OperationId,
}

impl Ran {
    /// The completion event; panics when the run didn't complete.
    pub(super) fn complete(&self) -> WriteCompleteEvent {
        let complete = self.events.complete.lock_ignore_poison();
        assert!(
            self.events.errors.lock_ignore_poison().is_empty(),
            "the run failed: {:?}",
            self.events.errors.lock_ignore_poison()
        );
        complete.first().cloned().expect("the run completed")
    }
}

pub(super) async fn settled(events: &CollectorEventSink) {
    wait_until_async(WAIT, "the change to settle", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
}
