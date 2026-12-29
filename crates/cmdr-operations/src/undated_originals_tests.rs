//! The originals a move leaves on a device that dates nothing, and the delete a person may ask for once
//! it's done (#2552, `delete/undated_originals.rs`). ❗ It's for good, so nearly every cell here is about
//! a file that has to stay.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::metadata::MetadataAsk;
use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::{InMemoryVolume, ListingProgress, Volume, VolumeError, VolumeReadStream};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OpKind, OperationId, RollbackState, SkipReason};
use tokio_util::sync::CancellationToken;

use crate::event_sinks::CollectorEventSink;
use crate::host::{OperationEventSink, SinkDecorator};
use crate::types::{
    ConflictResolution, RetryOutcome, StartAnswers, UndatedOriginalsAnswer as Answer,
    UndatedOriginalsOutcome as Outcome, VolumeCopyConfig, WriteCompleteEvent, WriteErrorEvent,
};
use crate::undo_test_support::Journaled;

type Answering<'a, T> = Pin<Box<dyn Future<Output = Result<T, VolumeError>> + Send + 'a>>;

fn at(path: &str) -> &AppPath {
    AppPath::from_normalized(path).expect("a canonical path")
}

/// What somebody does to the device at one moment of an operation.
type Meanwhile = Box<dyn Fn(&InMemoryVolume) + Send + Sync>;

/// A case of doubt: what it is, and somebody bringing it about.
type Doubt = (&'static str, fn(&Rig));

/// What became of a copy, and somebody bringing it about on its volume.
type CopysFate = (&'static str, fn(&InMemoryVolume));

/// A camera: it numbers its files, and dates none but the ones in `dated`.
struct Camera {
    inner: Arc<InMemoryVolume>,
    dated: Mutex<HashSet<AppPathBuf>>,
    /// It doesn't answer for these.
    silent: Mutex<HashSet<AppPathBuf>>,
    /// It has no right to read these.
    unreadable: Mutex<HashSet<AppPathBuf>>,
    /// It says no size for these.
    sizeless: Mutex<HashSet<AppPathBuf>>,
    /// When it took these photos, which some cameras say though they date no file.
    captured: Mutex<HashMap<AppPathBuf, u64>>,
    numbers: bool,
    /// Added to every number, as after a new connection.
    numbered_from: AtomicU64,
    generation: AtomicU64,
    listings: AtomicUsize,
    /// Runs once that many folders were listed as a move's source.
    meanwhile: Mutex<Option<(usize, Meanwhile)>>,
    /// Runs right after the first file went.
    after_a_delete: Mutex<Option<Meanwhile>>,
    /// Every file it was asked to delete.
    asked_to_delete: Mutex<Vec<AppPathBuf>>,
    /// The listings a phone answers a stat from, as MTP's does for five seconds, by folder. `None`: it
    /// has a stat of its own.
    remembered: Mutex<Option<HashMap<AppPathBuf, Vec<FileEntry>>>>,
}

impl Camera {
    fn new(numbers: bool) -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::new(InMemoryVolume::new("Camera").with_space_info(10_000_000, 10_000_000)),
            dated: Mutex::default(),
            silent: Mutex::default(),
            unreadable: Mutex::default(),
            sizeless: Mutex::default(),
            captured: Mutex::default(),
            numbers,
            numbered_from: AtomicU64::new(0),
            generation: AtomicU64::new(1),
            listings: AtomicUsize::new(0),
            meanwhile: Mutex::default(),
            after_a_delete: Mutex::default(),
            asked_to_delete: Mutex::default(),
            remembered: Mutex::default(),
        })
    }

    /// From now on it's a phone, which tells of these folders as they are now, whatever becomes of them.
    async fn remember(&self, folders: &[&str]) {
        let mut remembered = HashMap::new();
        for folder in folders {
            let rows = self.rows(self.inner.list_directory(at(folder), None).await).await;
            remembered.insert(at(folder).to_owned(), rows.expect("lists"));
        }
        *self.remembered.lock_ignore_poison() = Some(remembered);
    }

    fn remembers(&self, folder: &AppPath) -> Option<Vec<FileEntry>> {
        self.remembered.lock_ignore_poison().as_ref()?.get(folder).cloned()
    }

    /// The file at `path` as it is, whatever an old listing says.
    async fn look(&self, path: &AppPath) -> Result<FileEntry, VolumeError> {
        if self.silent.lock_ignore_poison().contains(path) {
            return Err(VolumeError::IoError {
                message: "no answer".into(),
                raw_os_error: None,
            });
        }
        Ok(self.row(self.inner.get_metadata(path).await?).await)
    }

    async fn row(&self, mut row: FileEntry) -> FileEntry {
        let path = row.path.as_app_path().to_owned();
        if !self.dated.lock_ignore_poison().contains(&path) {
            row.modified_at = None;
        }
        row.created_at = self.captured.lock_ignore_poison().get(&path).copied();
        if self.sizeless.lock_ignore_poison().contains(&path) {
            row.size = None;
        }
        let node = self.inner.node_identity(&path).await.ok().flatten();
        row.inode = node
            .filter(|_| self.numbers)
            .map(|node| node.inode + self.numbered_from.load(Ordering::SeqCst));
        row
    }

    async fn rows(&self, rows: Result<Vec<FileEntry>, VolumeError>) -> Result<Vec<FileEntry>, VolumeError> {
        let mut told = Vec::new();
        for row in rows? {
            told.push(self.row(row).await);
        }
        Ok(told)
    }

    fn reads(&self, path: &AppPath) -> Result<(), VolumeError> {
        match self.unreadable.lock_ignore_poison().contains(path) {
            true => Err(VolumeError::PermissionDenied {
                path: path.wire().into_owned(),
                raw_os_error: None,
            }),
            false => Ok(()),
        }
    }

    async fn has(&self, path: &str) -> bool {
        self.inner.exists(at(path)).await
    }
}

crate::forward_volume_methods!(impl Volume for Camera, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn connection_generation(&self) -> Option<u64> {
        Some(self.generation.load(Ordering::SeqCst))
    }
    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Answering<'a, Vec<FileEntry>> {
        Box::pin(async move {
            match self.remembers(path) {
                Some(rows) => Ok(rows),
                None => self.rows(self.inner.list_directory(path, on_progress).await).await,
            }
        })
    }
    fn list_directory_with_cancel<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
        _cancel: Option<&'a CancellationToken>,
    ) -> Answering<'a, Vec<FileEntry>> {
        self.list_directory(path, on_progress)
    }
    fn list_directory_as_source<'a>(&'a self, path: &'a AppPath) -> Answering<'a, Vec<FileEntry>> {
        Box::pin(async move {
            let nth = self.listings.fetch_add(1, Ordering::SeqCst) + 1;
            let due = self.meanwhile.lock_ignore_poison().take_if(|(at, _)| *at == nth);
            if let Some((_, meanwhile)) = due {
                meanwhile(&self.inner);
            }
            self.list_directory(path, None).await
        })
    }
    fn list_files_again<'a>(&'a self, dir: &'a AppPath, _files: &'a [AppPathBuf]) -> Answering<'a, Vec<FileEntry>> {
        self.list_directory(dir, None)
    }
    fn get_metadata<'a>(&'a self, path: &'a AppPath) -> Answering<'a, FileEntry> {
        Box::pin(async move {
            match path.parent().and_then(|folder| self.remembers(folder)) {
                Some(rows) => rows
                    .into_iter()
                    .find(|row| row.path.as_app_path() == path)
                    .ok_or_else(|| VolumeError::NotFound(path.wire().into_owned())),
                None => self.look(path).await,
            }
        })
    }
    fn fresh_metadata<'a>(&'a self, path: &'a AppPath) -> Answering<'a, FileEntry> {
        Box::pin(self.look(path))
    }
    fn open_read_stream<'a>(&'a self, path: &'a AppPath) -> Answering<'a, Box<dyn VolumeReadStream>> {
        Box::pin(async move {
            self.reads(path)?;
            self.inner.open_read_stream(path).await
        })
    }
    fn open_read_stream_with_hint<'a>(
        &'a self,
        path: &'a AppPath,
        size_hint: Option<u64>,
    ) -> Answering<'a, Box<dyn VolumeReadStream>> {
        Box::pin(async move {
            self.reads(path)?;
            self.inner.open_read_stream_with_hint(path, size_hint).await
        })
    }
    fn open_read_stream_for_copy<'a>(
        &'a self,
        path: &'a AppPath,
        size_hint: Option<u64>,
        ask: MetadataAsk,
    ) -> Answering<'a, Box<dyn VolumeReadStream>> {
        Box::pin(async move {
            self.reads(path)?;
            self.inner.open_read_stream_for_copy(path, size_hint, ask).await
        })
    }
    fn stat_lists_the_parent(&self) -> bool {
        self.remembered.lock_ignore_poison().is_some()
    }
    fn delete<'a>(&'a self, path: &'a AppPath) -> Answering<'a, ()> {
        Box::pin(async move {
            self.asked_to_delete.lock_ignore_poison().push(path.to_owned());
            let gone = self.inner.delete(path).await;
            // A phone's delete drops its folder's listing.
            if let (Some(remembered), Some(folder)) = (&mut *self.remembered.lock_ignore_poison(), path.parent()) {
                remembered.remove(folder);
            }
            let after = self.after_a_delete.lock_ignore_poison().take();
            if let Some(after) = after {
                after(&self.inner);
            }
            gone
        })
    }
    // As some servers do: with whatever is in it.
    fn delete_directory<'a>(&'a self, path: &'a AppPath, cancel: Option<&'a CancellationToken>) -> Answering<'a, ()> {
        Box::pin(async move {
            for row in self.inner.list_directory(path, None).await? {
                self.inner.delete(row.path.as_app_path()).await?;
            }
            self.inner.delete_directory(path, cancel).await
        })
    }
    fn delete_files<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
    ) -> Pin<Box<dyn Future<Output = Vec<Result<(), VolumeError>>> + Send + 'a>> {
        Box::pin(async move {
            let mut answers = Vec::new();
            for path in paths {
                answers.push(self.delete(path).await);
            }
            answers
        })
    }
});

/// A camera and a dated drive, both registered.
struct Rig {
    engine: Journaled,
    camera: Arc<Camera>,
    drive: Arc<InMemoryVolume>,
}

const FILES: [&str; 3] = ["/dcim/100/a.jpg", "/dcim/100/b.jpg", "/dcim/c.jpg"];

impl Rig {
    async fn new() -> Self {
        Self::with(Camera::new(true)).await
    }

    /// `/dcim` with [`FILES`] in it, none of them dated.
    async fn with(camera: Arc<Camera>) -> Self {
        Self::on(Journaled::new(), camera).await
    }

    async fn on(engine: Journaled, camera: Arc<Camera>) -> Self {
        let drive = Arc::new(InMemoryVolume::new("Drive").with_space_info(10_000_000, 10_000_000));
        let volumes = engine.engine.volumes();
        volumes.register(&test_volume_id("camera"), Arc::clone(&camera) as Arc<dyn Volume>);
        volumes.register(&test_volume_id("drive"), Arc::clone(&drive) as Arc<dyn Volume>);
        for folder in ["/dcim", "/dcim/100"] {
            camera.inner.create_directory(at(folder)).await.expect("mkdir");
        }
        for file in FILES {
            camera.inner.create_file(at(file), b"old!").await.expect("seed");
        }
        Self { engine, camera, drive }
    }

    /// Moves `source` to the drive as `initiator`, and answers the move's id and its completion.
    async fn move_as(
        &self,
        source: &str,
        initiator: Initiator,
        config: VolumeCopyConfig,
    ) -> (OperationId, WriteCompleteEvent) {
        let events = Arc::new(CollectorEventSink::new());
        let started = self
            .engine
            .engine
            .start_volume_move(
                Arc::clone(&events) as Arc<dyn OperationEventSink>,
                test_volume_id("camera"),
                vec![at(source).to_owned()],
                test_volume_id("drive"),
                "/".into(),
                VolumeCopyConfig {
                    progress_interval_ms: 0,
                    ..config
                },
                initiator,
                None,
            )
            .await
            .expect("the move starts");
        settled(&events).await;
        self.engine.log.writer().flush_blocking().expect("the journal drains");
        let complete = events.complete.lock_ignore_poison();
        assert_eq!(complete.len(), 1, "{:?}", events.errors.lock_ignore_poison());
        (OperationId::from_wire(started.operation_id), complete[0].clone())
    }

    async fn move_away(&self, source: &str) -> OperationId {
        let (id, done) = self.move_as(source, Initiator::User, VolumeCopyConfig::default()).await;
        assert!(asked_about(&done) > 0, "precondition: the originals wait for an answer");
        id
    }

    /// Answers Delete, and hands back what the delete said once it was over.
    async fn delete(&self, moved: &OperationId) -> (OperationId, WriteCompleteEvent) {
        self.answer_with(moved, Answer::Delete).await
    }

    async fn answer_with(&self, moved: &OperationId, answer: Answer) -> (OperationId, WriteCompleteEvent) {
        let events = Arc::new(CollectorEventSink::new());
        let sink = Arc::clone(&events) as Arc<dyn OperationEventSink>;
        let outcome = self.engine.engine.answer_undated_originals(sink, moved, answer);
        let Outcome::Deleting { operation_id } = outcome else {
            panic!("it deletes: {outcome:?}")
        };
        settled(&events).await;
        self.engine.log.writer().flush_blocking().expect("the journal drains");
        let complete = events.complete.lock_ignore_poison();
        assert_eq!(complete.len(), 1, "{:?}", events.errors.lock_ignore_poison());
        (OperationId::from_wire(operation_id), complete[0].clone())
    }

    fn answer(&self, moved: &OperationId, answer: Answer) -> Outcome {
        let sink = Arc::new(CollectorEventSink::new());
        self.engine.engine.answer_undated_originals(sink, moved, answer)
    }

    async fn left_on_the_camera(&self) -> Vec<&'static str> {
        let mut left = Vec::new();
        for file in FILES {
            if self.camera.has(file).await {
                left.push(file);
            }
        }
        left
    }
}

/// Keeps a failed operation for its Retry, as the app's sink does.
struct KeepsFailures(Arc<CollectorEventSink>, crate::Operations);

impl SinkDecorator for KeepsFailures {
    fn inner(&self) -> &dyn OperationEventSink {
        &*self.0
    }
    fn emit_error(&self, event: WriteErrorEvent) {
        let id = OperationId::from_wire(event.operation_id.clone());
        self.1.retain_failure(&id, event.operation_type, &event.error);
        self.0.emit_error(event);
    }
}

/// Another file under `path`, as long as the one that was there.
fn another_file_takes(volume: &InMemoryVolume, path: &str) {
    futures_util::future::FutureExt::now_or_never(async {
        volume.delete(at(path)).await.expect("gone");
        volume.create_file(at(path), b"new!").await.expect("another");
    })
    .expect("in memory, so at once");
}

async fn settled(events: &CollectorEventSink) {
    cmdr_fs::testing::wait_until_async(Duration::from_secs(20), "the operation settles", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
}

fn asked_about(done: &WriteCompleteEvent) -> u32 {
    done.appeared_during_move.as_ref().map_or(0, |left| left.undated_count)
}

fn stayed(done: &WriteCompleteEvent) -> u32 {
    done.appeared_during_move.as_ref().map_or(0, |left| left.unproven_count)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn originals_that_match_their_copies_go_and_so_do_the_folders_they_leave_empty() {
    for source in ["/dcim", "/dcim/c.jpg"] {
        let rig = Rig::new().await;
        let (moved, done) = rig.move_as(source, Initiator::User, VolumeCopyConfig::default()).await;
        let files = if source == "/dcim" { 3 } else { 1 };
        assert_eq!((stayed(&done), asked_about(&done)), (files, files), "{source}");
        assert_eq!(rig.left_on_the_camera().await.len(), 3, "the move itself takes none");

        let (_, deleted) = rig.delete(&moved).await;

        assert_eq!(
            (deleted.files_processed, deleted.files_skipped),
            (files as usize, 0),
            "{source}"
        );
        assert!(deleted.appeared_during_move.is_none(), "{source}: nothing stayed");
        assert_eq!(rig.left_on_the_camera().await.len(), 3 - files as usize, "{source}");
        assert_eq!(rig.camera.has("/dcim").await, source != "/dcim", "{source}");
        assert!(
            rig.drive
                .exists(at(if source == "/dcim" { FILES[0] } else { "/c.jpg" }))
                .await
        );
    }
}

/// ❗ A move that carries on past failures (`carry_on.rs`): an original whose copy failed is the only one
/// there is. Nobody is asked about it, and the delete of the others leaves it, with every folder above it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_original_whose_copy_failed_is_never_offered_and_never_goes() {
    // What's picked, the original that won't read, and how many others wait for an answer.
    let cells = [
        ("/dcim", FILES[0], 2),
        ("/dcim", FILES[2], 2),
        ("/dcim/100", FILES[1], 1),
    ];
    for (source, failed, others) in cells {
        let engine = Journaled::with(|engine| engine.carrying_on_past_failures());
        let rig = Rig::on(engine, Camera::new(true)).await;
        rig.camera.unreadable.lock_ignore_poison().insert(at(failed).to_owned());

        let (moved, done) = rig.move_as(source, Initiator::User, VolumeCopyConfig::default()).await;
        let list = done.not_transferred.as_ref().expect("a list");
        assert_eq!(list.files, 1, "{failed}: {list:?}");
        assert_eq!(list.items[0].path, failed);
        assert_eq!(asked_about(&done), others, "❗ {failed} isn't one of them");
        assert_eq!(rig.left_on_the_camera().await.len(), 3, "the move itself takes none");

        let (_, deleted) = rig.delete(&moved).await;

        assert_eq!(deleted.files_processed, others as usize, "{failed}");
        assert!(
            rig.camera.has(failed).await,
            "❗ {failed} is gone, and it was the only one"
        );
        let asked_to_delete = rig.camera.asked_to_delete.lock_ignore_poison().clone();
        assert!(
            !asked_to_delete.iter().any(|path| path.as_app_path() == at(failed)),
            "❗ {failed}"
        );
        assert_eq!(rig.left_on_the_camera().await.len(), 3 - others as usize, "{failed}");
    }
    // One picked by itself leaves nothing to ask about at all.
    let engine = Journaled::with(|engine| engine.carrying_on_past_failures());
    let rig = Rig::on(engine, Camera::new(true)).await;
    rig.camera
        .unreadable
        .lock_ignore_poison()
        .insert(at(FILES[2]).to_owned());
    let (moved, done) = rig
        .move_as(FILES[2], Initiator::User, VolumeCopyConfig::default())
        .await;
    assert_eq!(asked_about(&done), 0);
    let outcome = rig.answer(&moved, Answer::Delete);
    assert!(!matches!(outcome, Outcome::Deleting { .. }), "❗ {outcome:?}");
    assert!(rig.camera.has(FILES[2]).await);
}

/// ❗ Everything somebody may have done between the move and the answer that makes one original, or its
/// copy, another one than the move saw.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_original_in_any_doubt_stays_while_the_others_go() {
    let doubts: [Doubt; 9] = [
        ("the original got longer", |rig| {
            rig.camera
                .inner
                .replace_file_from_outside(at(FILES[0]), b"longer".to_vec(), 5);
        }),
        ("another file took the original's name, as long as it was", |rig| {
            another_file_takes(&rig.camera.inner, FILES[0]);
        }),
        ("the device dates it by now", |rig| {
            rig.camera.dated.lock_ignore_poison().insert(at(FILES[0]).to_owned());
        }),
        ("the device says no size any more", |rig| {
            rig.camera.sizeless.lock_ignore_poison().insert(at(FILES[0]).to_owned());
        }),
        ("the device doesn't answer for it", |rig| {
            rig.camera.silent.lock_ignore_poison().insert(at(FILES[0]).to_owned());
        }),
        ("the copy is gone", |rig| {
            futures_util::future::FutureExt::now_or_never(rig.drive.delete(at(FILES[0])))
                .expect("at once")
                .expect("gone");
        }),
        ("the copy got longer", |rig| {
            rig.drive.replace_file_from_outside(at(FILES[0]), b"longer".to_vec(), 5);
        }),
        ("the copy was saved over at the same length", |rig| {
            rig.drive.replace_file_from_outside(at(FILES[0]), b"new!".to_vec(), 5);
        }),
        ("a folder took the copy's name", |rig| {
            futures_util::future::FutureExt::now_or_never(async {
                rig.drive.delete(at(FILES[0])).await.expect("gone");
                rig.drive.create_directory(at(FILES[0])).await.expect("a folder");
            })
            .expect("in memory, so at once");
        }),
    ];
    for (doubt, happens) in doubts {
        let rig = Rig::new().await;
        let moved = rig.move_away("/dcim").await;
        happens(&rig);

        let (_, deleted) = rig.delete(&moved).await;

        assert_eq!(rig.left_on_the_camera().await, [FILES[0]], "{doubt}");
        assert_eq!((stayed(&deleted), deleted.files_skipped), (1, 1), "{doubt}: it says so");
    }
}

/// A camera may say when it took a photo, though it dates no file. Another photo that got the same
/// number and is as long shows by that alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_photo_taken_at_another_time_stays() {
    for source in ["/dcim", FILES[2]] {
        for another in [true, false] {
            let rig = Rig::new().await;
            let taken = |when| {
                rig.camera
                    .captured
                    .lock_ignore_poison()
                    .insert(at(FILES[2]).to_owned(), when)
            };
            taken(1_700_000_000);
            let moved = rig.move_away(source).await;
            if another {
                taken(1_700_000_060);
            }

            rig.delete(&moved).await;

            assert_eq!(rig.camera.has(FILES[2]).await, another, "{source}");
        }
    }
}

/// The same for an original picked by itself, which no folder's listing speaks for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_picked_by_itself_stays_in_doubt_too() {
    let doubts: [Doubt; 5] = [
        ("another file took the original's name, as long as it was", |rig| {
            another_file_takes(&rig.camera.inner, FILES[2]);
        }),
        ("the original got longer", |rig| {
            rig.camera
                .inner
                .replace_file_from_outside(at(FILES[2]), b"longer".to_vec(), 5);
        }),
        ("the device doesn't answer for it", |rig| {
            rig.camera.silent.lock_ignore_poison().insert(at(FILES[2]).to_owned());
        }),
        ("the copy got longer", |rig| {
            rig.drive.replace_file_from_outside(at("/c.jpg"), b"longer".to_vec(), 5);
        }),
        ("the camera was connected anew", |rig| {
            rig.camera.generation.fetch_add(1, Ordering::SeqCst);
        }),
    ];
    for (doubt, happens) in doubts {
        let rig = Rig::new().await;
        let moved = rig.move_away(FILES[2]).await;
        happens(&rig);

        let (_, deleted) = rig.delete(&moved).await;

        assert!(rig.camera.has(FILES[2]).await, "{doubt}");
        assert_eq!(stayed(&deleted), 1, "{doubt}");
    }
}

/// ❗ A phone has no stat of one file, and its listing may be from before the person answered. So each
/// file is asked about by itself, and so is its copy when that's on a phone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_phones_old_listing_never_speaks_for_a_file() {
    let doubts: [Doubt; 4] = [
        ("the original got longer", |rig| {
            rig.camera
                .inner
                .replace_file_from_outside(at(FILES[2]), b"longer".to_vec(), 5);
        }),
        ("another file took the original's name, as long as it was", |rig| {
            another_file_takes(&rig.camera.inner, FILES[2]);
        }),
        ("the device doesn't answer for it", |rig| {
            rig.camera.silent.lock_ignore_poison().insert(at(FILES[2]).to_owned());
        }),
        ("the phone dates it by now", |rig| {
            rig.camera.dated.lock_ignore_poison().insert(at(FILES[2]).to_owned());
        }),
    ];
    for source in ["/dcim", FILES[2]] {
        for (doubt, happens) in doubts {
            let rig = Rig::new().await;
            let moved = rig.move_away(source).await;
            rig.camera.remember(&["/", "/dcim", "/dcim/100"]).await;
            happens(&rig);

            let (_, deleted) = rig.delete(&moved).await;

            assert!(rig.camera.has(FILES[2]).await, "{source}: {doubt}");
            assert_eq!(stayed(&deleted), 1, "{source}: {doubt}");
            assert_eq!(rig.camera.has(FILES[0]).await, source != "/dcim", "{source}: {doubt}");
        }
    }
}

/// One that somebody took off the phone meanwhile isn't deleted by its name either.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_phones_old_listing_never_brings_a_file_back() {
    for source in ["/dcim", FILES[2]] {
        let rig = Rig::new().await;
        let moved = rig.move_away(source).await;
        rig.camera.remember(&["/", "/dcim", "/dcim/100"]).await;
        rig.camera.inner.delete(at(FILES[2])).await.expect("somebody takes it");

        let (_, deleted) = rig.delete(&moved).await;

        let asked = rig.camera.asked_to_delete.lock_ignore_poison().clone();
        assert!(!asked.contains(&at(FILES[2]).to_owned()), "{source}");
        assert_eq!(stayed(&deleted), 0, "{source}");
    }
}

/// The copy may be on a phone as well, whose listing is as old.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_on_a_phone_is_asked_about_by_itself() {
    let gone: [CopysFate; 2] = [
        ("the copy is gone", |phone| {
            futures_util::future::FutureExt::now_or_never(phone.delete(at("/c.jpg")))
                .expect("at once")
                .expect("gone");
        }),
        ("another file took its name", |phone| {
            another_file_takes(phone, "/c.jpg")
        }),
    ];
    for (label, happens) in gone {
        let phone = Camera::new(true);
        let mut rig = Rig::new().await;
        rig.drive = Arc::clone(&phone.inner);
        let volumes = rig.engine.engine.volumes();
        volumes.register(&test_volume_id("drive"), Arc::clone(&phone) as Arc<dyn Volume>);
        let moved = rig.move_away(FILES[2]).await;
        phone.remember(&["/"]).await;
        happens(&phone.inner);

        let (_, deleted) = rig.delete(&moved).await;

        assert!(rig.camera.has(FILES[2]).await, "{label}");
        assert_eq!(stayed(&deleted), 1, "{label}");
    }
}

/// A phone numbers its files anew each time it connects, so an old number may name another file now, and
/// another device can come up under the same id.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_device_connected_anew_keeps_everything() {
    let anew: [Doubt; 3] = [
        ("other numbers", |rig| {
            rig.camera.numbered_from.store(1_000, Ordering::SeqCst);
        }),
        ("the same numbers on another connection", |rig| {
            rig.camera.generation.fetch_add(1, Ordering::SeqCst);
        }),
        ("another volume under its id", |rig| {
            let twin = Camera {
                inner: Arc::clone(&rig.camera.inner),
                ..Arc::into_inner(Camera::new(true)).expect("just made")
            };
            let volumes = rig.engine.engine.volumes();
            volumes.register(&test_volume_id("camera"), Arc::new(twin));
        }),
    ];
    for (label, happens) in anew {
        let rig = Rig::new().await;
        let moved = rig.move_away("/dcim").await;
        happens(&rig);

        let (_, deleted) = rig.delete(&moved).await;

        assert_eq!(rig.left_on_the_camera().await, FILES, "{label}");
        assert_eq!(stayed(&deleted), 3, "{label}");
    }
}

/// ❗ The look is right before each file's own delete, ❌ not once for all of them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_changes_while_the_others_go_stays() {
    // `/dcim/100/a.jpg` goes first.
    for (saved, copy) in [
        ("/dcim/100/b.jpg", None),
        (FILES[2], None),
        (FILES[2], Some("/dcim/c.jpg")),
    ] {
        let rig = Rig::new().await;
        let moved = rig.move_away("/dcim").await;
        let drive = Arc::clone(&rig.drive);
        *rig.camera.after_a_delete.lock_ignore_poison() = Some(Box::new(move |camera| {
            let (volume, at_path) = copy.map_or((camera, saved), |copy| (&*drive, copy));
            volume.replace_file_from_outside(at(at_path), b"longer".to_vec(), 5);
        }));

        rig.delete(&moved).await;

        assert_eq!(rig.left_on_the_camera().await, [saved], "copy: {copy:?}");
    }
}

/// ❗ Some servers delete a folder with everything in it, so nothing may have turned up there since.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_turns_up_while_the_others_go_keeps_its_folder() {
    let rig = Rig::new().await;
    let moved = rig.move_away("/dcim").await;
    *rig.camera.after_a_delete.lock_ignore_poison() = Some(Box::new(|camera| {
        futures_util::future::FutureExt::now_or_never(camera.create_file(at("/dcim/100/new.jpg"), b"new"))
            .expect("memory answers at once")
            .expect("new");
    }));

    rig.delete(&moved).await;

    assert_eq!(rig.left_on_the_camera().await, [""; 0]);
    assert!(rig.camera.has("/dcim/100/new.jpg").await);
}

/// One that somebody took meanwhile isn't deleted by its name: another file may turn up there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_original_thats_gone_already_is_never_asked_for_by_name() {
    for source in ["/dcim", FILES[2]] {
        let rig = Rig::new().await;
        let moved = rig.move_away(source).await;
        rig.camera.inner.delete(at(FILES[2])).await.expect("somebody takes it");

        let (_, deleted) = rig.delete(&moved).await;

        assert!(
            !rig.camera
                .asked_to_delete
                .lock_ignore_poison()
                .contains(&at(FILES[2]).to_owned()),
            "{source}"
        );
        assert_eq!(stayed(&deleted), 0, "{source}");
    }
}

/// Only what lacks a date and nothing else is offered: ❌ not one that changed, that turned up, that
/// nobody answered for, or that says no number or size.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_but_a_missing_date_puts_an_original_up_for_a_delete() {
    // A dated one that somebody saved, and one that turned up, while the move ran.
    let rig = Rig::new().await;
    let dated = at(FILES[2]).to_owned();
    rig.camera.dated.lock_ignore_poison().insert(dated.clone());
    let walk = 2;
    *rig.camera.meanwhile.lock_ignore_poison() = Some((
        walk + 1,
        Box::new(move |camera| {
            camera.replace_file_from_outside(&dated, b"new!".to_vec(), 4_000_000_000);
            futures_util::future::FutureExt::now_or_never(camera.create_file(at("/dcim/new.jpg"), b"new"))
                .expect("at once")
                .expect("it turned up");
        }),
    ));
    let (moved, done) = rig.move_as("/dcim", Initiator::User, VolumeCopyConfig::default()).await;
    let left = done.appeared_during_move.as_ref().expect("some stayed");
    assert_eq!((left.changed_count, left.item_count), (1, 1), "precondition");
    assert_eq!((left.unproven_count, left.undated_count), (2, 2));
    rig.delete(&moved).await;
    assert_eq!(rig.left_on_the_camera().await, [FILES[2]]);
    assert!(rig.camera.has("/dcim/new.jpg").await);
    assert!(!rig.camera.has("/dcim/100").await, "this one is empty by now");

    // A device that numbers nothing: another file of the same size would look the same.
    let rig = Rig::with(Camera::new(false)).await;
    let (moved, done) = rig.move_as("/dcim", Initiator::User, VolumeCopyConfig::default()).await;
    assert_eq!((stayed(&done), asked_about(&done)), (3, 0));
    assert_eq!(rig.answer(&moved, Answer::Delete), Outcome::NothingWaits);

    // One without a size, and one nobody answers for.
    let rig = Rig::new().await;
    rig.camera.sizeless.lock_ignore_poison().insert(at(FILES[0]).to_owned());
    let (_, done) = rig.move_as("/dcim", Initiator::User, VolumeCopyConfig::default()).await;
    assert_eq!((stayed(&done), asked_about(&done)), (3, 2));
}

/// A copy that somebody saved over before the move was done isn't one to delete an original for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_that_changed_before_the_move_was_done_puts_no_original_up() {
    let rig = Rig::new().await;
    let drive = Arc::clone(&rig.drive);
    let walk = 2;
    *rig.camera.meanwhile.lock_ignore_poison() = Some((
        walk + 1,
        Box::new(move |_| drive.replace_file_from_outside(at("/dcim/c.jpg"), b"longer".to_vec(), 5)),
    ));

    let moved = rig.move_away("/dcim").await;
    rig.delete(&moved).await;

    assert_eq!(rig.left_on_the_camera().await, [FILES[2]]);
}

/// A name that was taken at the destination: the copy is the one the move wrote, whatever its name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_under_another_name_is_the_one_looked_at() {
    for its_copy_is_there in [true, false] {
        let rig = Rig::new().await;
        for folder in ["/dcim", "/dcim/100"] {
            rig.drive.create_directory(at(folder)).await.expect("mkdir");
        }
        rig.drive
            .create_file(at(FILES[0]), b"mine")
            .await
            .expect("somebody's own");
        let config = VolumeCopyConfig {
            conflict_resolution: ConflictResolution::Rename,
            ..VolumeCopyConfig::default()
        };
        let (moved, done) = rig.move_as("/dcim", Initiator::User, config).await;
        assert_eq!(asked_about(&done), 3);
        assert!(rig.drive.exists(at("/dcim/100/a (1).jpg")).await, "precondition");
        if !its_copy_is_there {
            rig.drive.delete(at("/dcim/100/a (1).jpg")).await.expect("gone");
        }

        rig.delete(&moved).await;

        assert_eq!(rig.camera.has(FILES[0]).await, !its_copy_is_there);
    }
}

/// A file the person skipped has no copy, so it's never in question.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_skipped_file_stays() {
    let rig = Rig::new().await;
    for folder in ["/dcim", "/dcim/100"] {
        rig.drive.create_directory(at(folder)).await.expect("mkdir");
    }
    // As long as the original, so nothing but the skip tells them apart.
    rig.drive
        .create_file(at(FILES[0]), b"mine")
        .await
        .expect("somebody's own");
    let config = VolumeCopyConfig {
        conflict_resolution: ConflictResolution::Skip,
        ..VolumeCopyConfig::default()
    };
    let (moved, done) = rig.move_as("/dcim", Initiator::User, config).await;
    assert_eq!(asked_about(&done), 2);

    rig.delete(&moved).await;

    assert_eq!(rig.left_on_the_camera().await, [FILES[0]]);
}

/// ❗ A folder goes only once nothing is in it, and never one the move didn't walk.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_with_something_new_in_it_stays_with_it() {
    let rig = Rig::new().await;
    let moved = rig.move_away("/dcim").await;
    for (path, folder) in [("/dcim/100/.DS_Store", false), ("/dcim/empty", true)] {
        match folder {
            true => rig.camera.inner.create_directory(at(path)).await.expect("mkdir"),
            false => rig.camera.inner.create_file(at(path), b"").await.expect("new"),
        };
    }

    rig.delete(&moved).await;

    assert_eq!(rig.left_on_the_camera().await, [""; 0]);
    assert!(rig.camera.has("/dcim/100/.DS_Store").await);
    assert!(rig.camera.has("/dcim/empty").await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_counts_once_and_only_for_the_move_it_names() {
    let rig = Rig::new().await;
    let moved = rig.move_away("/dcim").await;
    assert_eq!(
        rig.answer(&OperationId::from_wire("op-nobody-knows"), Answer::Delete),
        Outcome::NothingWaits
    );
    assert_eq!(rig.answer(&moved, Answer::Keep), Outcome::Kept);
    assert_eq!(rig.answer(&moved, Answer::Delete), Outcome::NothingWaits, "they stay");
    assert_eq!(rig.left_on_the_camera().await, FILES);

    let rig = Rig::new().await;
    let moved = rig.move_away("/dcim").await;
    rig.delete(&moved).await;
    rig.camera.inner.create_directory(at("/dcim")).await.expect("mkdir");
    rig.camera.inner.create_file(at(FILES[2]), b"old!").await.expect("back");
    assert_eq!(rig.answer(&moved, Answer::Delete), Outcome::NothingWaits);
    assert!(rig.camera.has(FILES[2]).await);
}

/// ❗ "Always do this" is a person's word for the moves they start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_no_person_started_never_deletes_by_the_setting() {
    let brought_its_answers = VolumeCopyConfig {
        answers: Some(StartAnswers::skipping_clashes()),
        ..VolumeCopyConfig::default()
    };
    for (initiator, config) in [
        (Initiator::AiClient, VolumeCopyConfig::default()),
        (Initiator::Agent, VolumeCopyConfig::default()),
        (Initiator::AgentEdited, VolumeCopyConfig::default()),
        (Initiator::User, brought_its_answers),
    ] {
        let rig = Rig::new().await;
        let (moved, done) = rig.move_as("/dcim", initiator, config).await;
        assert_eq!(
            (stayed(&done), asked_about(&done)),
            (3, 3),
            "{initiator:?}: it hears that they stayed"
        );

        assert_eq!(
            rig.answer(&moved, Answer::DeleteAsAlways),
            Outcome::AskThePerson,
            "{initiator:?}"
        );
        assert_eq!(rig.left_on_the_camera().await, FILES, "{initiator:?}");

        // The person says so then.
        rig.delete(&moved).await;
        assert_eq!(rig.left_on_the_camera().await, [""; 0], "{initiator:?}");
    }
}

/// ❗ A Retry is a person's click, but the move it repeats is still an agent's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_of_an_agents_move_never_deletes_by_the_setting() {
    for (initiator, goes_by_the_setting) in [
        (Initiator::AiClient, false),
        (Initiator::Agent, false),
        (Initiator::AgentEdited, false),
        (Initiator::User, true),
    ] {
        let rig = Rig::new().await;
        rig.camera.silent.lock_ignore_poison().insert(at(FILES[2]).to_owned());
        let events = Arc::new(CollectorEventSink::new());
        let start = rig.engine.engine.start_volume_move(
            Arc::new(KeepsFailures(Arc::clone(&events), (*rig.engine.engine).clone())),
            test_volume_id("camera"),
            vec![at(FILES[2]).to_owned()],
            test_volume_id("drive"),
            "/".into(),
            VolumeCopyConfig {
                progress_interval_ms: 0,
                // The first copy landed.
                conflict_resolution: ConflictResolution::Rename,
                ..VolumeCopyConfig::default()
            },
            initiator,
            None,
        );
        let started = start.await.expect("the move starts");
        settled(&events).await;
        assert_eq!(events.errors.lock_ignore_poison().len(), 1, "precondition: it fails");
        events.settled.lock_ignore_poison().clear();
        rig.camera.silent.lock_ignore_poison().clear();
        let failed = OperationId::from_wire(started.operation_id);
        let retried = rig.engine.engine.retry_failed_operation(&failed).await;
        let Ok(RetryOutcome::Started { operation_id }) = retried else {
            panic!("{initiator:?}: it starts again: {retried:?}")
        };
        settled(&events).await;
        let moved = OperationId::from_wire(operation_id);

        if goes_by_the_setting {
            rig.answer_with(&moved, Answer::DeleteAsAlways).await;
            assert!(!rig.camera.has(FILES[2]).await);
        } else {
            let outcome = rig.answer(&moved, Answer::DeleteAsAlways);
            assert_eq!(outcome, Outcome::AskThePerson, "{initiator:?}");
            assert!(rig.camera.has(FILES[2]).await, "{initiator:?}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_own_move_deletes_by_the_setting() {
    let rig = Rig::new().await;
    let moved = rig.move_away("/dcim").await;

    rig.answer_with(&moved, Answer::DeleteAsAlways).await;

    assert_eq!(rig.left_on_the_camera().await, [""; 0]);
}

/// Each answer is about its own move's files, also while another move off the same device waits for one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_moves_off_one_device_are_answered_apart() {
    let rig = Rig::new().await;
    let folder = rig.move_away("/dcim/100").await;
    let file = rig.move_away(FILES[2]).await;

    assert_eq!(rig.answer(&folder, Answer::Keep), Outcome::Kept);
    rig.delete(&file).await;
    assert_eq!(rig.left_on_the_camera().await, [FILES[0], FILES[1]]);

    // Both answered at once.
    let rig = Rig::new().await;
    let folder = rig.move_away("/dcim/100").await;
    let file = rig.move_away(FILES[2]).await;
    let ((_, of_the_folder), (_, of_the_file)) = tokio::join!(rig.delete(&folder), rig.delete(&file));
    assert_eq!((of_the_folder.files_processed, of_the_file.files_processed), (2, 1));
    assert_eq!(rig.left_on_the_camera().await, [""; 0]);
}

/// The same file moved twice, since the first move left it standing: whoever takes its name after the
/// first delete isn't in either.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_two_moves_left_goes_once() {
    let rig = Rig::new().await;
    let first = rig.move_away(FILES[2]).await;
    let config = VolumeCopyConfig {
        conflict_resolution: ConflictResolution::Rename,
        ..VolumeCopyConfig::default()
    };
    let (second, done) = rig.move_as(FILES[2], Initiator::User, config).await;
    assert_eq!(asked_about(&done), 1, "precondition");
    rig.delete(&first).await;
    assert!(!rig.camera.has(FILES[2]).await);
    rig.camera
        .inner
        .create_file(at(FILES[2]), b"new!")
        .await
        .expect("another");

    let (_, deleted) = rig.delete(&second).await;

    assert!(rig.camera.has(FILES[2]).await);
    assert_eq!(stayed(&deleted), 1);
}

/// ❗ An undo that starts while the originals go: every file is somewhere afterwards, whichever of the
/// two had it first.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_undo_started_while_the_originals_go_loses_nothing() {
    let rig = Rig::new().await;
    let moved = rig.move_away("/dcim").await;
    let engine = rig.engine.engine.clone();
    let first_went = Arc::new(AtomicUsize::new(0));
    let undo_waits = Arc::new(AtomicUsize::new(0));
    let (went, waits) = (Arc::clone(&first_went), Arc::clone(&undo_waits));
    *rig.camera.after_a_delete.lock_ignore_poison() = Some(Box::new(move |_| {
        went.store(1, Ordering::SeqCst);
        // Holds the delete until the undo is there too.
        cmdr_fs::testing::wait_until(Duration::from_secs(5), "the undo is there too", || {
            engine.live_operation_ids().len() > 1
        });
        waits.store(1, Ordering::SeqCst);
    }));

    let undo = async {
        cmdr_fs::testing::wait_until_async(Duration::from_secs(20), "the first original goes", || {
            first_went.load(Ordering::SeqCst) == 1
        })
        .await;
        rig.engine.undo(&moved).await
    };
    let (_, report) = tokio::join!(rig.delete(&moved), undo);

    assert_eq!(
        undo_waits.load(Ordering::SeqCst),
        1,
        "precondition: they met: {report:?}"
    );
    for file in FILES {
        let (home, away) = (rig.camera.has(file).await, rig.drive.exists(at(file)).await);
        assert!(home || away, "{file} is nowhere: {report:?}");
        let volume: &InMemoryVolume = if home { &rig.camera.inner } else { &rig.drive };
        assert_eq!(
            volume.get_metadata(at(file)).await.expect("there").size,
            Some(4),
            "{file}"
        );
    }
}

/// The history counts them as copied until the originals are gone, and an undo leaves both files.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_undo_before_the_delete_keeps_both_files_and_takes_the_question_back() {
    let rig = Rig::new().await;
    let moved = rig.move_away("/dcim").await;
    let row = rig.engine.row(&moved);
    assert_eq!((row.items_done, row.originals_kept), (3, 3), "copied, not moved");

    let report = rig.engine.undo(&moved).await;

    // The three files, and the two folders the copies are in.
    assert_eq!((report.restored, report.skipped), (0, 5), "{report:?}");
    for file in FILES {
        assert!(rig.camera.has(file).await && rig.drive.exists(at(file)).await, "{file}");
    }
    let skips = &report.operations[0].skips;
    assert!(
        skips
            .iter()
            .any(|skip| (skip.reason, skip.count) == (SkipReason::BothKept, 3)),
        "{skips:?}"
    );
    assert_eq!(rig.answer(&moved, Answer::Delete), Outcome::NothingWaits);
    assert_eq!(rig.left_on_the_camera().await, FILES);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_undo_after_the_delete_brings_every_file_home() {
    let rig = Rig::new().await;
    let moved = rig.move_away("/dcim").await;
    let (deleted, _) = rig.delete(&moved).await;
    let row = rig.engine.row(&moved);
    assert_eq!((row.items_done, row.originals_kept), (3, 0), "moved by now");
    let own = rig.engine.row(&deleted);
    assert_eq!(
        (own.kind, own.items_done, own.initiator),
        (OpKind::Delete, 3, Initiator::User)
    );
    assert_eq!(own.rollback_state, RollbackState::NotRollbackable);
    assert_eq!(rig.engine.items(&deleted).len(), 3);

    let report = rig.engine.undo(&moved).await;

    // The two folders the move made there count too.
    assert_eq!((report.restored, report.skipped), (5, 0), "{report:?}");
    assert_eq!(rig.left_on_the_camera().await, FILES);
    for file in FILES {
        assert!(!rig.drive.exists(at(file)).await, "{file}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_keeps_what_is_left_and_the_history_says_what_went() {
    let rig = Rig::new().await;
    let moved = rig.move_away("/dcim").await;
    let engine = rig.engine.engine.clone();
    // The files in `/dcim/100` go first, so the one in `/dcim` is left by then.
    *rig.camera.after_a_delete.lock_ignore_poison() = Some(Box::new(move |_| {
        for id in engine.live_operation_ids() {
            engine.cancel_write_operation(&id, false);
        }
    }));

    let events = Arc::new(CollectorEventSink::new());
    let sink = Arc::clone(&events) as Arc<dyn OperationEventSink>;
    let outcome = rig.engine.engine.answer_undated_originals(sink, &moved, Answer::Delete);
    let Outcome::Deleting { operation_id } = outcome else {
        panic!("it deletes: {outcome:?}")
    };
    settled(&events).await;
    rig.engine.log.writer().flush_blocking().expect("drains");

    let left = rig.left_on_the_camera().await;
    assert!(left.contains(&FILES[2]), "{left:?}");
    assert!(left.len() < FILES.len(), "one had gone: {left:?}");
    assert_eq!(events.cancelled.lock_ignore_poison().len(), 1);
    let gone = (FILES.len() - left.len()) as u64;
    let deleted = rig.engine.row(&OperationId::from_wire(operation_id));
    assert_eq!(
        (deleted.execution_status, deleted.items_done),
        (ExecutionStatus::Canceled, gone)
    );
    assert_eq!(
        rig.engine.row(&moved).originals_kept,
        left.len() as u64,
        "and the move's own history has them as moved"
    );
}
