//! "Move into the archive" where there's no trash: the permanent delete after the
//! compress takes only originals that are still what went into the archive.
//!
//! Every cell runs the two operations the app runs, a compress that remembers its
//! originals and the delete that names it, and changes the source in between or
//! while the compress writes.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cmdr_fs::app_path;
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::os_junk_files::OsJunkFiles;
use cmdr_fs::testing::{TestDir, wait_until_async};
use cmdr_fs::volume::{InMemoryVolume, ListingProgress, Volume, VolumeError};
use cmdr_operation_log::types::{Initiator, SkipReason};

use crate::OperationEventSink;
use crate::event_sinks::CollectorEventSink;
use crate::testing::{TestOperations, app_path_of};
use crate::types::{
    AppearedDuringMove, ConflictInfo, DryRunResult, ScanProgressEvent, VolumeCopyConfig, WriteCancelledEvent,
    WriteCompleteEvent, WriteConflictResolvedEvent, WriteErrorEvent, WriteOperationConfig, WriteOperationPhase,
    WriteProgressEvent, WriteSettledEvent, WriteSourceItemDoneEvent,
};

pub(super) const WAIT: Duration = Duration::from_secs(5);
pub(super) const LOCAL: &str = "root";
pub(super) const REMOTE: &str = "test-server";

/// Collects every event, and runs `act` on each progress of `phase` until it answers `true`.
pub(super) struct ActOn {
    pub(super) inner: CollectorEventSink,
    phase: WriteOperationPhase,
    act: Mutex<Option<Box<dyn FnMut() -> bool + Send>>>,
}

impl ActOn {
    /// Acts once, on the first progress of `phase`.
    pub(super) fn new(phase: WriteOperationPhase, act: impl FnOnce() + Send + 'static) -> Arc<Self> {
        let mut act = Some(act);
        Self::until(phase, move || {
            if let Some(act) = act.take() {
                act();
            }
            true
        })
    }

    pub(super) fn until(phase: WriteOperationPhase, act: impl FnMut() -> bool + Send + 'static) -> Arc<Self> {
        Arc::new(Self {
            inner: CollectorEventSink::new(),
            phase,
            act: Mutex::new(Some(Box::new(act))),
        })
    }

    pub(super) fn quiet() -> Arc<Self> {
        Self::new(WriteOperationPhase::Compressing, || {})
    }

    pub(super) async fn ended(&self) {
        wait_until_async(WAIT, "a terminal event", || {
            !self.inner.complete.lock_ignore_poison().is_empty()
                || !self.inner.errors.lock_ignore_poison().is_empty()
                || !self.inner.cancelled.lock_ignore_poison().is_empty()
        })
        .await;
    }

    pub(super) async fn completed(&self) -> WriteCompleteEvent {
        self.ended().await;
        let complete = self.inner.complete.lock_ignore_poison();
        complete
            .first()
            .cloned()
            .unwrap_or_else(|| panic!("must complete: {:?}", self.inner.errors.lock_ignore_poison()))
    }
}

impl OperationEventSink for ActOn {
    fn emit_progress(&self, event: WriteProgressEvent) {
        if event.phase == self.phase {
            let mut act = self.act.lock_ignore_poison();
            if act.as_mut().is_some_and(|act| act()) {
                *act = None;
            }
        }
        self.inner.emit_progress(event);
    }
    fn emit_complete(&self, event: WriteCompleteEvent) {
        self.inner.emit_complete(event);
    }
    fn emit_cancelled(&self, event: WriteCancelledEvent) {
        self.inner.emit_cancelled(event);
    }
    fn emit_error(&self, event: WriteErrorEvent) {
        self.inner.emit_error(event);
    }
    fn emit_conflict(&self, event: crate::ArmedConflict) {
        self.inner.emit_conflict(event);
    }
    fn emit_conflict_resolved(&self, event: WriteConflictResolvedEvent) {
        self.inner.emit_conflict_resolved(event);
    }
    fn emit_source_item_done(&self, event: WriteSourceItemDoneEvent) {
        self.inner.emit_source_item_done(event);
    }
    fn emit_scan_progress(&self, event: ScanProgressEvent) {
        self.inner.emit_scan_progress(event);
    }
    fn emit_scan_conflict(&self, conflict: ConflictInfo) {
        self.inner.emit_scan_conflict(conflict);
    }
    fn emit_dry_run_complete(&self, result: DryRunResult) {
        self.inner.emit_dry_run_complete(result);
    }
    fn emit_settled(&self, event: WriteSettledEvent) {
        self.inner.emit_settled(event);
    }
}

/// One engine with the boot volume as `root`, and a scratch folder on it for the
/// archive and the local sources.
///
/// `root` starts where the app mounts it, `C:/` on Windows. Over a bare `/` an undo can't say
/// there that an original went: `C:/…` lies outside that root, so a missing file proves nothing.
pub(super) struct Cell {
    pub(super) engine: TestOperations,
    tmp: TestDir,
}

impl Cell {
    pub(super) fn new() -> Self {
        Self::on(TestOperations::new())
    }

    pub(super) fn on(engine: TestOperations) -> Self {
        let boot_volume = crate::local_disk::folder_volume(
            "Test root",
            cmdr_fs::mount_layout::boot_volume_root(),
            crate::host::testing::pane_order_host(),
        );
        engine.volumes().register(LOCAL, boot_volume);
        Self {
            engine,
            tmp: TestDir::on_system_drive("packed"),
        }
    }

    pub(super) fn local(&self, rel: &str) -> PathBuf {
        rel.split('/')
            .fold(self.tmp.to_path_buf(), |path, name| path.join(name))
    }

    /// Writes `rel` with `bytes`, last saved an hour ago.
    pub(super) fn write(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        let path = self.local(rel);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
        std::fs::write(&path, bytes).expect("write");
        set_modified(&path, an_hour_ago());
        path
    }

    /// Registers an in-memory server holding `files`, each last saved an hour ago.
    pub(super) async fn server(&self, files: &[(&str, &[u8])]) -> Arc<InMemoryVolume> {
        let server = Arc::new(InMemoryVolume::new("Testnas").with_lane_key("test-server-lane"));
        server.create_directory(app_path!("/docs")).await.expect("mkdir");
        server.create_directory(app_path!("/docs/sub")).await.expect("mkdir");
        for (path, bytes) in files {
            let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
            if !folder.is_empty() && !server.exists(&posix(folder)).await {
                server.create_directory(&posix(folder)).await.expect("mkdir");
            }
            server.create_file(&posix(path), bytes).await.expect("seed");
            server.set_modified_at(&*posix(path), Some(unix(an_hour_ago())));
        }
        self.engine
            .volumes()
            .register(REMOTE, Arc::clone(&server) as Arc<dyn Volume>);
        server
    }

    pub(super) async fn compress(&self, volume: &str, sources: &[AppPathBuf], events: &Arc<ActOn>) -> String {
        self.compress_as("out.zip", OsJunkFiles::Include, volume, sources, events)
            .await
    }

    /// [`Self::compress`] into an archive of this name, whose extension picks the format.
    pub(super) async fn compress_as(
        &self,
        archive: &str,
        os_junk_files: OsJunkFiles,
        volume: &str,
        sources: &[AppPathBuf],
        events: &Arc<ActOn>,
    ) -> String {
        let operation_id = self
            .start_compress(archive, os_junk_files, volume, sources, events)
            .await;
        events.completed().await;
        assert!(self.local(archive).exists(), "precondition: the archive is there");
        operation_id
    }

    async fn start_compress(
        &self,
        archive: &str,
        os_junk_files: OsJunkFiles,
        volume: &str,
        sources: &[AppPathBuf],
        events: &Arc<ActOn>,
    ) -> String {
        self.engine
            .start_volume_compress(
                Arc::clone(events) as Arc<dyn OperationEventSink>,
                volume.to_string(),
                sources.to_vec(),
                LOCAL.to_string(),
                app_path_of(&self.local(archive)).wire().into_owned(),
                VolumeCopyConfig {
                    remember_originals: true,
                    os_junk_files,
                    progress_interval_ms: 0,
                    ..VolumeCopyConfig::default()
                },
                None,
                Initiator::User,
            )
            .await
            .expect("start the compress")
            .operation_id
    }

    pub(super) async fn start_delete(
        &self,
        volume: &str,
        sources: &[AppPathBuf],
        packed_by: &str,
        events: &Arc<ActOn>,
    ) -> String {
        self.engine
            .delete_files_start(
                Arc::clone(events) as Arc<dyn OperationEventSink>,
                sources.to_vec(),
                WriteOperationConfig {
                    packed_by: Some(packed_by.to_string()),
                    progress_interval_ms: 0,
                    ..WriteOperationConfig::default()
                },
                Some(volume.to_string()),
                Initiator::User,
                None,
            )
            .await
            .expect("start the delete")
            .operation_id
    }

    pub(super) async fn delete(&self, volume: &str, sources: &[AppPathBuf], packed_by: &str) -> WriteCompleteEvent {
        let events = ActOn::quiet();
        self.start_delete(volume, sources, packed_by, &events).await;
        events.completed().await
    }
}

pub(super) fn posix(path: &str) -> AppPathBuf {
    AppPathBuf::parse(path, app_path::PathFlavor::Posix).expect("a plain path")
}

pub(super) fn an_hour_ago() -> SystemTime {
    SystemTime::now() - Duration::from_secs(3600)
}

pub(super) fn unix(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH).expect("after 1970").as_secs()
}

pub(super) fn set_modified(path: &Path, at: SystemTime) {
    std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("open")
        .set_modified(at)
        .expect("set the date");
}

/// Writes `more` on to the end of the file at `path`, as an app does with its log.
pub(super) fn append_to(path: &Path, more: &'static [u8]) -> impl FnOnce() + Send + 'static {
    let path = path.to_path_buf();
    move || {
        use std::io::Write as _;
        let mut log = std::fs::OpenOptions::new()
            .append(true)
            .open(path)
            .expect("open the log");
        log.write_all(more).expect("write on");
    }
}

/// (appeared, changed, unproven)
/// How many files went, and how many originals stayed, each of those with the one reason they share.
pub(super) fn went_and_kept(done: &WriteCompleteEvent) -> (usize, usize) {
    let kept = done
        .skip_reasons
        .iter()
        .find(|said| said.reason == SkipReason::OriginalKept);
    let kept = kept.map_or(0, |said| said.count);
    assert_eq!(done.files_skipped, kept, "nothing else is left out: {done:?}");
    (done.files_processed - done.files_skipped, kept)
}

pub(super) fn counts(left: Option<AppearedDuringMove>) -> (u32, u32, u32) {
    left.map_or((0, 0, 0), |left| {
        (left.item_count, left.changed_count, left.unproven_count)
    })
}

#[tokio::test]
async fn a_local_folder_nothing_touched_goes_whole() {
    let cell = Cell::new();
    cell.write("docs/a.txt", b"aaaa");
    cell.write("docs/sub/b.txt", b"bb");
    std::fs::create_dir(cell.local("docs/empty")).expect("mkdir");
    let sources = [app_path_of(&cell.local("docs"))];
    let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;

    let done = cell.delete(LOCAL, &sources, &packed_by).await;

    assert!(!cell.local("docs").exists());
    assert_eq!((done.files_processed, done.bytes_processed), (2, 6));
    assert!(done.appeared_during_move.is_none(), "a clean move says nothing extra");
}

/// The case the brief names: one file of a folder saved during the compress (the
/// same length, so only its date and node can tell), another added. Both stay with
/// the folders holding them, and everything else goes.
#[tokio::test]
async fn a_local_file_saved_or_added_during_the_compress_stays_with_its_folder() {
    let cell = Cell::new();
    cell.write("docs/a.txt", b"aaaa");
    let saved = cell.write("docs/sub/b.txt", b"first");
    cell.write("docs/other/c.txt", b"c");
    let added = cell.local("docs/added.txt");
    let (saved_in_sink, added_in_sink) = (saved.clone(), added.clone());
    let events = ActOn::new(WriteOperationPhase::Compressing, move || {
        std::fs::write(&saved_in_sink, b"final").expect("save over");
        std::fs::write(&added_in_sink, b"new").expect("add");
    });
    let sources = [app_path_of(&cell.local("docs"))];
    let packed_by = cell.compress(LOCAL, &sources, &events).await;

    let done = cell.delete(LOCAL, &sources, &packed_by).await;

    assert_eq!(std::fs::read(&saved).expect("kept"), b"final");
    assert_eq!(std::fs::read(&added).expect("kept"), b"new");
    assert!(!cell.local("docs/a.txt").exists(), "an untouched file goes");
    assert!(!cell.local("docs/other").exists(), "an untouched folder goes");
    let left = done.appeared_during_move.expect("what stayed is news");
    assert_eq!(left.folder_name, "docs");
    assert_eq!(counts(Some(left)), (1, 1, 0));
}

/// ❗ A log that never stops growing goes into the archive as it was when the compress began, so
/// the archive lacks the lines since. Its original stays with its folder, and every other one goes.
#[tokio::test]
async fn a_file_that_grew_while_it_was_packed_stays() {
    for archive in ["out.zip", "out.7z"] {
        let cell = Cell::new();
        let quiet = cell.write("docs/a.txt", b"aaaa");
        let grown = cell.write("docs/sub/live.log", b"line");
        let events = ActOn::new(WriteOperationPhase::Compressing, append_to(&grown, b" and line"));
        let sources = [app_path_of(&cell.local("docs"))];
        let packed_by = cell
            .compress_as(archive, OsJunkFiles::Include, LOCAL, &sources, &events)
            .await;

        let done = cell.delete(LOCAL, &sources, &packed_by).await;

        assert_eq!(std::fs::read(&grown).expect("kept"), b"line and line", "{archive}");
        assert!(!quiet.exists(), "{archive}: an untouched file goes");
        assert_eq!(counts(done.appeared_during_move), (0, 1, 0), "{archive}");
    }
}

/// ❗ A server can list a file that's being written at its old size and date (an NTFS folder does,
/// until the writer closes it). Then only the read finds the extra bytes, and nothing the delete
/// can ask later shows them, so what the read found has to count.
#[tokio::test]
async fn a_file_that_grew_stays_even_when_its_server_never_says_so() {
    let cell = Cell::new();
    let server = cell
        .server(&[("/docs/a.txt", b"aaaa"), ("/docs/live.log", b"line")])
        .await;
    cell.engine.volumes().register(
        REMOTE,
        Arc::new(ListsOldSizes {
            inner: Arc::clone(&server),
        }) as Arc<dyn Volume>,
    );
    let dated = unix(an_hour_ago());
    let writer = Arc::clone(&server);
    let events = ActOn::new(WriteOperationPhase::Compressing, move || {
        writer.replace_file_from_outside(app_path!("/docs/live.log"), b"line and line".to_vec(), dated);
        writer.set_modified_at(Path::new("/docs/live.log"), Some(dated));
    });
    let sources = [posix("/docs")];
    let packed_by = cell.compress(REMOTE, &sources, &events).await;

    let done = cell.delete(REMOTE, &sources, &packed_by).await;

    assert!(server.exists(app_path!("/docs/live.log")).await, "the grown file stays");
    assert!(!server.exists(app_path!("/docs/a.txt")).await, "an untouched file goes");
    assert_eq!(counts(done.appeared_during_move), (0, 1, 0));
}

/// A server that lists `live.log` as it was before someone wrote on.
struct ListsOldSizes {
    inner: Arc<InMemoryVolume>,
}

impl ListsOldSizes {
    fn as_before(mut entry: FileEntry) -> FileEntry {
        if &*entry.name.wire() == "live.log" {
            entry.size = Some(4);
        }
        entry
    }
}

crate::forward_volume_methods!(impl Volume for ListsOldSizes, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let rows = self.inner.list_directory(path, on_progress).await?;
            Ok(rows.into_iter().map(Self::as_before).collect())
        })
    }
    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        Box::pin(async move { self.inner.get_metadata(path).await.map(Self::as_before) })
    }
});

/// The confirmation can wait for hours: a save between the compress and the
/// person's yes counts too.
#[tokio::test]
async fn a_file_replaced_or_grown_after_the_compress_stays() {
    let cell = Cell::new();
    let grown = cell.write("docs/log.txt", b"line");
    let replaced = cell.write("docs/photo.raw", b"old!");
    let untouched = cell.write("note.txt", b"note");
    let sources = [app_path_of(&cell.local("docs")), app_path_of(&untouched)];
    let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;
    std::fs::write(&grown, b"line and line").expect("grow");
    // A replacement that keeps the size and the date: only the node is another one.
    let swapped = cell.write("swap.tmp", b"new!");
    let date = std::fs::metadata(&replaced).expect("stat").modified().expect("date");
    set_modified(&swapped, date);
    std::fs::rename(&swapped, &replaced).expect("replace");

    let done = cell.delete(LOCAL, &sources, &packed_by).await;

    assert_eq!(std::fs::read(&grown).expect("kept"), b"line and line");
    assert_eq!(std::fs::read(&replaced).expect("kept"), b"new!");
    assert!(!untouched.exists());
    assert_eq!(counts(done.appeared_during_move), (0, 2, 0));
}

/// The judgment is per file, right before its own delete: a save while the
/// delete runs keeps the file.
#[tokio::test]
async fn a_local_file_saved_while_the_delete_runs_stays() {
    let cell = Cell::new();
    let first = cell.write("first.txt", b"1111");
    let second = cell.write("second.txt", b"2222");
    let sources = [app_path_of(&first), app_path_of(&second)];
    let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;
    let in_sink = second.clone();
    let events = ActOn::new(WriteOperationPhase::Deleting, move || {
        std::fs::write(&in_sink, b"3333").expect("save over");
    });

    cell.start_delete(LOCAL, &sources, &packed_by, &events).await;
    let done = events.completed().await;

    assert!(!first.exists());
    assert_eq!(std::fs::read(&second).expect("kept"), b"3333");
    assert_eq!(counts(done.appeared_during_move), (0, 1, 0));
}

/// On a FAT or exFAT stick macOS keeps a file's tags in a `._name` file beside it, and
/// takes that along when the file is deleted. So new tags are a change of the file: the
/// archive has only the old ones.
#[tokio::test]
async fn a_file_tagged_while_cmdr_asks_stays_with_its_new_tags() {
    let cell = Cell::new();
    let tagged = cell.write("docs/tagged.txt", b"same");
    let companion = cell.write("docs/._tagged.txt", b"old tags");
    let first_tag = cell.write("docs/first-tag.txt", b"same");
    cell.write("docs/plain.txt", b"same");
    let sources = [app_path_of(&cell.local("docs"))];
    let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;
    std::fs::write(&companion, b"new tags").expect("tag");
    std::fs::write(cell.local("docs/._first-tag.txt"), b"new tags").expect("tag");

    let done = cell.delete(LOCAL, &sources, &packed_by).await;

    assert!(tagged.exists() && first_tag.exists());
    assert_eq!(std::fs::read(&companion).expect("kept"), b"new tags");
    assert!(cell.local("docs/._first-tag.txt").exists());
    assert!(!cell.local("docs/plain.txt").exists(), "an untouched file goes");
    assert_eq!(
        counts(done.appeared_during_move),
        (0, 2, 0),
        "a file and its tags are one item"
    );
}

/// The other way round: a file that stays keeps the tags it had, a file added since
/// counts once, and an untouched pair goes whole, whichever of the two is listed first.
#[tokio::test]
async fn a_file_that_stays_keeps_its_tags_and_an_untouched_pair_goes_whole() {
    let cell = Cell::new();
    for n in 0..8 {
        cell.write(&format!("docs/pair/{n}.txt"), b"same");
        cell.write(&format!("docs/pair/._{n}.txt"), b"tags");
    }
    cell.write("docs/._pair", b"folder tags");
    let saved = cell.write("docs/sub/saved.txt", b"first");
    cell.write("docs/sub/._saved.txt", b"tags");
    cell.write("docs/._sub", b"folder tags");
    let sources = [app_path_of(&cell.local("docs"))];
    let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;
    std::fs::write(&saved, b"final").expect("save over");
    std::fs::write(cell.local("docs/sub/new.txt"), b"new").expect("add");
    std::fs::write(cell.local("docs/sub/._new.txt"), b"tags").expect("add");

    let done = cell.delete(LOCAL, &sources, &packed_by).await;

    assert_eq!(std::fs::read(&saved).expect("kept"), b"final");
    assert_eq!(
        std::fs::read(cell.local("docs/sub/._saved.txt")).expect("kept"),
        b"tags"
    );
    assert!(cell.local("docs/._sub").exists(), "a folder that stays keeps its tags");
    assert!(cell.local("docs/sub/._new.txt").exists());
    assert!(!cell.local("docs/pair").exists(), "an untouched folder goes");
    assert!(!cell.local("docs/._pair").exists(), "with its tags");
    assert_eq!(counts(done.appeared_during_move), (1, 1, 0));
}

/// Hidden files shown and everything selected: `._name` sorts before its file, and
/// deleting it first would read as a change of that file.
#[tokio::test]
async fn a_selected_file_and_its_selected_tags_both_go() {
    let cell = Cell::new();
    let companion = cell.write("._a.txt", b"tags");
    let file = cell.write("a.txt", b"aaaa");
    let sources = [app_path_of(&companion), app_path_of(&file)];
    let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;

    let done = cell.delete(LOCAL, &sources, &packed_by).await;

    assert!(!file.exists() && !companion.exists());
    assert_eq!(counts(done.appeared_during_move), (0, 0, 0));
}

#[tokio::test]
async fn a_file_that_became_a_folder_stays_with_everything_in_it() {
    let cell = Cell::new();
    let file = cell.write("docs/a", b"aaaa");
    let sources = [app_path_of(&cell.local("docs"))];
    let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;
    std::fs::remove_file(&file).expect("remove");
    std::fs::create_dir(&file).expect("mkdir");
    std::fs::write(file.join("inner.txt"), b"x").expect("write");

    cell.delete(LOCAL, &sources, &packed_by).await;

    assert!(cell.local("docs/a/inner.txt").exists());
}

#[tokio::test]
async fn a_server_keeps_what_was_saved_or_added_and_lets_the_rest_go() {
    let cell = Cell::new();
    let server = cell
        .server(&[
            ("/docs/a.txt", b"aaaa"),
            ("/docs/sub/b.txt", b"bbbb"),
            ("/docs/sub/c.txt", b"cccc"),
        ])
        .await;
    let sources = [posix("/docs")];
    let packed_by = cell.compress(REMOTE, &sources, &ActOn::quiet()).await;
    // The same size, saved now; and a newcomer.
    server.set_modified_at(Path::new("/docs/sub/b.txt"), Some(unix(SystemTime::now())));
    server
        .create_file(app_path!("/docs/sub/new.txt"), b"new")
        .await
        .expect("add");

    let done = cell.delete(REMOTE, &sources, &packed_by).await;

    assert!(server.exists(app_path!("/docs/sub/b.txt")).await);
    assert!(server.exists(app_path!("/docs/sub/new.txt")).await);
    assert!(!server.exists(app_path!("/docs/a.txt")).await);
    assert!(!server.exists(app_path!("/docs/sub/c.txt")).await);
    assert_eq!(went_and_kept(&done), (2, 1), "the newcomer was never an original");
    assert_eq!(counts(done.appeared_during_move), (1, 1, 0));
}

#[tokio::test]
async fn a_server_folder_nothing_touched_goes_whole() {
    let cell = Cell::new();
    let server = cell
        .server(&[("/docs/a.txt", b"aaaa"), ("/docs/sub/b.txt", b"bbbb")])
        .await;
    let sources = [posix("/docs")];
    let packed_by = cell.compress(REMOTE, &sources, &ActOn::quiet()).await;

    let done = cell.delete(REMOTE, &sources, &packed_by).await;

    assert!(!server.exists(app_path!("/docs")).await);
    assert_eq!(done.files_processed, 2);
    assert_eq!(counts(done.appeared_during_move), (0, 0, 0));
}

/// A share that drops mid-delete is waited for, and the sweep judges everything
/// again once it's back: a file someone saved over meanwhile stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_saved_while_the_server_was_away_stays() {
    use crate::transfer::outage_volume_test_support::{OutageVolume, RenameDrop};

    let cell = Cell::new();
    let inner = cell.server(&[("/docs/a.txt", b"aaaa"), ("/docs/b.txt", b"bbbb")]).await;
    let nas = OutageVolume::wrap(Arc::clone(&inner), "test-server-lane");
    cell.engine.volumes().register(REMOTE, nas.clone() as Arc<dyn Volume>);
    let sources = [posix("/docs")];
    let packed_by = cell.compress(REMOTE, &sources, &ActOn::quiet()).await;
    nas.drop_at_delete_of(Path::new("/docs/b.txt"), RenameDrop::BeforeTheServerSeesIt);

    let events = ActOn::quiet();
    let id = cell.start_delete(REMOTE, &sources, &packed_by, &events).await;
    let id = cmdr_operation_log::types::OperationId::from_wire(id);
    wait_until_async(WAIT, "the delete to wait for the server", || {
        cell.engine
            .registry()
            .get(&id)
            .is_some_and(|state| state.outage.waiting_for().is_some())
    })
    .await;
    inner.set_modified_at(Path::new("/docs/b.txt"), Some(unix(SystemTime::now())));
    nas.become_reachable();
    let done = events.completed().await;

    assert!(!inner.exists(app_path!("/docs/a.txt")).await);
    assert!(inner.exists(app_path!("/docs/b.txt")).await);
    assert_eq!(counts(done.appeared_during_move), (0, 1, 0));
}

/// A phone that reports no dates, and a date from the very second the compress
/// read the file: neither could show a same-size save, so both stay.
#[tokio::test]
async fn a_file_whose_date_cannot_show_a_save_stays() {
    let cell = Cell::new();
    let server = cell
        .server(&[
            ("/docs/dated.jpg", b"1111"),
            ("/docs/undated.jpg", b"2222"),
            ("/docs/fresh.jpg", b"3333"),
        ])
        .await;
    server.set_modified_at(Path::new("/docs/undated.jpg"), None);
    server.set_modified_at(Path::new("/docs/fresh.jpg"), Some(unix(SystemTime::now())));
    let sources = [posix("/docs")];
    let packed_by = cell.compress(REMOTE, &sources, &ActOn::quiet()).await;

    let done = cell.delete(REMOTE, &sources, &packed_by).await;

    assert!(!server.exists(app_path!("/docs/dated.jpg")).await);
    assert!(server.exists(app_path!("/docs/undated.jpg")).await);
    assert!(server.exists(app_path!("/docs/fresh.jpg")).await);
    assert_eq!(counts(done.appeared_during_move), (0, 0, 2));
}

/// The record lives in memory: after a restart nothing vouches for anything.
#[tokio::test]
async fn a_delete_naming_a_compress_nobody_remembers_keeps_everything() {
    let cell = Cell::new();
    let file = cell.write("a.txt", b"aaaa");

    let done = cell.delete(LOCAL, &[app_path_of(&file)], "op-long-gone").await;

    assert!(file.exists());
    assert_eq!(went_and_kept(&done), (0, 1));
    assert_eq!(counts(done.appeared_during_move), (0, 0, 1));
}

/// An item the compress never packed isn't its to vouch for.
#[tokio::test]
async fn a_source_the_compress_never_packed_stays() {
    let cell = Cell::new();
    let packed = cell.write("a.txt", b"aaaa");
    let stranger = cell.write("b.txt", b"bbbb");
    let packed_by = cell.compress(LOCAL, &[app_path_of(&packed)], &ActOn::quiet()).await;

    let sources = [app_path_of(&packed), app_path_of(&stranger)];
    let done = cell.delete(LOCAL, &sources, &packed_by).await;

    assert!(!packed.exists());
    assert!(stranger.exists());
    assert_eq!(counts(done.appeared_during_move), (0, 0, 1));
}

/// Sources inside a zip go by an edit of that zip, which can't tell its entries'
/// saves apart: they go only while the zip is the one the compress read. The history gets
/// one finished row for the edit, and none when every entry stayed.
#[tokio::test]
async fn entries_of_a_zip_go_only_while_the_zip_is_untouched() {
    for touched in [false, true] {
        let log = crate::testing::TestOperationLog::new("entries-of-a-zip");
        let cell = Cell::on(TestOperations::journaling_into(&log));
        let zip = cell.local("box.zip");
        let write_zip = |second: &[u8]| {
            let mut writer = zip::ZipWriter::new(std::fs::File::create(&zip).expect("create"));
            for (name, bytes) in [("a.txt", b"aaaa".as_slice()), ("b.txt", second)] {
                writer
                    .start_file(name, zip::write::SimpleFileOptions::default())
                    .expect("entry");
                std::io::Write::write_all(&mut writer, bytes).expect("bytes");
            }
            writer.finish().expect("finish");
            set_modified(&zip, an_hour_ago());
        };
        write_zip(b"bbbb");
        let zip_app = app_path_of(&zip);
        let archive: Arc<dyn Volume> = Arc::new(cmdr_archive::ArchiveVolume::new_at(
            crate::local_disk::folder_volume("disk", "/", crate::host::testing::pane_order_host()),
            zip_app.clone(),
            cmdr_archive::ArchiveFormat::Zip,
            crate::host::testing::pane_order_host(),
        ));
        cell.engine
            .volumes()
            .route(&zip_app, cmdr_fs::volume::RoutedKind::Archive, archive);
        let sources = [app_path_of(&zip.join("a.txt"))];
        let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;
        if touched {
            write_zip(b"longer than before");
        }

        let done = cell.delete(LOCAL, &sources, &packed_by).await;

        let mut read = zip::ZipArchive::new(std::fs::File::open(&zip).expect("open")).expect("zip");
        assert_eq!(read.by_name("a.txt").is_ok(), touched, "touched: {touched}");
        assert_eq!(counts(done.appeared_during_move), (0, 0, u32::from(touched)));
        log.writer().flush_blocking().expect("flush journal");
        let edits: Vec<String> = cmdr_operation_log::store::open_read_connection(log.db())
            .expect("read conn")
            .prepare("SELECT execution_status FROM operations WHERE archive_subkind = 'edit'")
            .expect("prepare")
            .query_map([], |row| row.get(0))
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("read the edits");
        let expected: &[&str] = if touched { &[] } else { &["done"] };
        assert_eq!(edits, expected, "touched: {touched}");
    }
}

/// A delete that stops half way can be tried again: the record outlives it.
#[tokio::test]
async fn a_cancelled_delete_stops_between_files_and_can_run_again() {
    let cell = Cell::new();
    let files: Vec<PathBuf> = (0..20).map(|n| cell.write(&format!("docs/{n}.txt"), b"aaaa")).collect();
    let sources = [app_path_of(&cell.local("docs"))];
    let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;
    let engine: crate::Operations = (*cell.engine).clone();
    let (tell, told) = std::sync::mpsc::channel::<String>();
    // Holds the delete at its first progress until its id is known, then cancels it.
    let events = ActOn::new(WriteOperationPhase::Deleting, move || {
        let id = told.recv_timeout(WAIT).expect("the delete's id");
        engine.cancel_write_operation(&cmdr_operation_log::types::OperationId::from_wire(id), false);
    });
    let operation_id = cell.start_delete(LOCAL, &sources, &packed_by, &events).await;
    tell.send(operation_id).expect("the sink waits");
    events.ended().await;
    assert_eq!(events.inner.cancelled.lock_ignore_poison().len(), 1);
    assert!(files.iter().any(|file| file.exists()), "it stopped before the end");

    cell.delete(LOCAL, &sources, &packed_by).await;

    assert!(!cell.local("docs").exists());
}
