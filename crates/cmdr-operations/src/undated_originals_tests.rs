//! The originals a move leaves on a device that dates nothing, and the delete a person may ask for once
//! it's done (#2552, `delete/undated_originals.rs`). ❗ It's for good, so nearly every cell here is about
//! a file that has to stay.

use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::{InMemoryVolume, ListingProgress, Volume, VolumeError};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OpKind, OperationId, RollbackState, SkipReason};
use tokio_util::sync::CancellationToken;

use crate::event_sinks::CollectorEventSink;
use crate::host::OperationEventSink;
use crate::types::{
    ConflictResolution, StartAnswers, UndatedOriginalsAnswer as Answer, UndatedOriginalsOutcome as Outcome,
    VolumeCopyConfig, WriteCompleteEvent,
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

/// A camera: it numbers its files, and dates none but the ones in `dated`.
struct Camera {
    inner: Arc<InMemoryVolume>,
    dated: Mutex<HashSet<AppPathBuf>>,
    /// It doesn't answer for these.
    silent: Mutex<HashSet<AppPathBuf>>,
    /// It says no size for these.
    sizeless: Mutex<HashSet<AppPathBuf>>,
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
}

impl Camera {
    fn new(numbers: bool) -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::new(InMemoryVolume::new("Camera").with_space_info(10_000_000, 10_000_000)),
            dated: Mutex::default(),
            silent: Mutex::default(),
            sizeless: Mutex::default(),
            numbers,
            numbered_from: AtomicU64::new(0),
            generation: AtomicU64::new(1),
            listings: AtomicUsize::new(0),
            meanwhile: Mutex::default(),
            after_a_delete: Mutex::default(),
            asked_to_delete: Mutex::default(),
        })
    }

    async fn row(&self, mut row: FileEntry) -> FileEntry {
        let path = row.path.as_app_path().to_owned();
        if !self.dated.lock_ignore_poison().contains(&path) {
            row.modified_at = None;
        }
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
        Box::pin(async move { self.rows(self.inner.list_directory(path, on_progress).await).await })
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
            if self.silent.lock_ignore_poison().contains(path) {
                return Err(VolumeError::IoError { message: "no answer".into(), raw_os_error: None });
            }
            Ok(self.row(self.inner.get_metadata(path).await?).await)
        })
    }
    fn delete<'a>(&'a self, path: &'a AppPath) -> Answering<'a, ()> {
        Box::pin(async move {
            self.asked_to_delete.lock_ignore_poison().push(path.to_owned());
            let gone = self.inner.delete(path).await;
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
        let engine = Journaled::new();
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
            futures_util::future::FutureExt::now_or_never(async {
                rig.camera.inner.delete(at(FILES[0])).await.expect("gone");
                rig.camera
                    .inner
                    .create_file(at(FILES[0]), b"new!")
                    .await
                    .expect("another");
            })
            .expect("in memory, so at once");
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

/// The same for an original picked by itself, which no folder's listing speaks for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_picked_by_itself_stays_in_doubt_too() {
    let doubts: [Doubt; 4] = [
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_own_move_deletes_by_the_setting() {
    let rig = Rig::new().await;
    let moved = rig.move_away("/dcim").await;

    rig.answer_with(&moved, Answer::DeleteAsAlways).await;

    assert_eq!(rig.left_on_the_camera().await, [""; 0]);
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
