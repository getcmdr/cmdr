//! "Move the rest" of a stopped move takes the original of a file that's in both places, once it has
//! compared the two (#261). ❗ Every other cell here is a pair where both have to stay.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::metadata::{CarriedMetadata, MetadataCaps, Xattr};
use cmdr_fs::testing::{TestDir, test_volume_id};
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeError};
use cmdr_operation_log::types::OperationId;

use crate::carry_on_retry_tests::{put, stands};
use crate::event_sinks::{CollectorEventSink, OperationEventSink};
use crate::host::SinkDecorator;
use crate::host::testing::scratch_disk_root;
use crate::testing::{TestOperations, app_path_buf, app_path_of};
use crate::transfer::move_op::test_support::run_local_move_engine;
use crate::transfer::volume::{FaultyOp, FaultyVolume, move_volumes_with_progress};
use crate::types::{
    Brought, ConflictResolution, LostMetadataClass, VolumeCopyConfig, WriteCompleteEvent, WriteOperationConfig,
    WriteOperationError, WriteOperationPhase, WriteProgressEvent,
};
use crate::undo_test_support::{Journaled, Route};

const BEFORE: u64 = 1_735_689_600;

fn denied(path: &str) -> VolumeError {
    VolumeError::PermissionDenied {
        path: path.to_owned(),
        raw_os_error: None,
    }
}

/// An attribute somebody gave a file.
fn wearing(note: &str) -> CarriedMetadata {
    let note = Xattr {
        name: "org.example.note".into(),
        value: note.as_bytes().to_vec(),
    };
    CarriedMetadata {
        xattrs: vec![note],
        ..CarriedMetadata::default()
    }
}

type Double = FaultyVolume<InMemoryVolume>;

/// A move from a server to a server that stopped at `/f/b.txt`, after `/f/a.txt` landed: `a` is in both.
struct Servers {
    journaled: Journaled,
    src: Arc<InMemoryVolume>,
    dst: Arc<InMemoryVolume>,
    first: OperationId,
}

impl Servers {
    async fn stopped() -> Self {
        Self::stopped_with(|volume| volume).await
    }

    /// `around_dst` wraps the destination, for the double a cell needs.
    async fn stopped_with(around_dst: impl FnOnce(Double) -> Double) -> Self {
        Self::stopped_between(MetadataCaps::NONE, MetadataCaps::NONE, around_dst).await
    }

    /// Between two servers that keep what `src_caps` and `dst_caps` say, `/f/a.txt` wearing a tag.
    async fn stopped_between(
        src_caps: MetadataCaps,
        dst_caps: MetadataCaps,
        around_dst: impl FnOnce(Double) -> Double,
    ) -> Self {
        let journaled = Journaled::with(|engine| engine);
        let make = |name: &str, caps| {
            let volume = InMemoryVolume::new(name).with_space_info(10_000_000, 10_000_000);
            Arc::new(volume.with_metadata_caps(caps))
        };
        let (src, dst) = (make("src", src_caps), make("dst", dst_caps));
        for file in ["/f/a.txt", "/f/b.txt"] {
            put(&src, file).await;
            src.set_modified_at(&app_path_buf(file), Some(BEFORE));
        }
        src.set_carried_metadata(&app_path_buf("/f/a.txt"), wearing("first"));
        dst.create_directory(&app_path_buf("/to")).await.expect("a folder");
        let faulty = FaultyVolume::wrapping(Arc::clone(&src)).with_max_concurrent_ops(1);
        let faulty = faulty.failing_call_at(FaultyOp::OpenReadStream, "/f/b.txt", 1, denied("/f/b.txt"));
        let volumes = journaled.engine.volumes();
        volumes.register(&test_volume_id("src"), faulty.arc() as Arc<dyn Volume>);
        let around = around_dst(FaultyVolume::wrapping(Arc::clone(&dst))).arc();
        volumes.register(&test_volume_id("dst"), around as Arc<dyn Volume>);
        let route = Route {
            is_move: true,
            from: "src",
            to: "dst",
        };
        let (into, sink) = (app_path_buf("/to"), journaled.keeping_rows());
        let picked = vec![app_path_buf("/f")];
        let first = journaled
            .transfer(route, picked, &into, ConflictResolution::Stop, sink)
            .await;
        let rig = Self {
            journaled,
            src,
            dst,
            first,
        };
        assert!(rig.a_is_in_both().await && !stands(&rig.dst, "/to/f/b.txt").await);
        rig
    }

    async fn a_is_in_both(&self) -> bool {
        stands(&self.src, "/f/a.txt").await && stands(&self.dst, "/to/f/a.txt").await
    }

    async fn move_the_rest(&self) -> (OperationId, WriteCompleteEvent) {
        self.journaled.retry(&self.first).await
    }

    /// Both stay, and the summary says "already there".
    async fn assert_both_stay(&self, cell: &str) {
        let (_, done) = self.move_the_rest().await;
        assert!(self.a_is_in_both().await, "❗ {cell}");
        assert_eq!((done.files_skipped, done.files_brought_before), (1, 1), "{cell}");
        assert!(stands(&self.dst, "/to/f/b.txt").await, "{cell}");
        assert!(!stands(&self.src, "/f/b.txt").await, "{cell}: the rest moved");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_original_goes_once_it_was_compared_with_its_copy() {
    let rig = Servers::stopped().await;

    let (id, done) = rig.move_the_rest().await;

    assert!(!stands(&rig.src, "/f").await, "❗ the folder is empty, so it went too");
    for landed in ["/to/f/a.txt", "/to/f/b.txt"] {
        assert!(stands(&rig.dst, landed).await, "❗ {landed}");
    }
    assert_eq!(done.files_processed, 2, "{done:?}");
    assert_eq!((done.files_skipped, done.files_brought_before), (0, 0), "{done:?}");
    let row = rig.journaled.row(&id);
    assert_eq!((row.items_done, row.items_brought_before), (2, 0));

    let undo = rig.journaled.undo(&id).await;

    for home in ["/f/a.txt", "/f/b.txt"] {
        assert!(stands(&rig.src, home).await, "❗ {home}: {undo:?}");
    }
    assert!(!stands(&rig.dst, "/to/f/a.txt").await, "{undo:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn other_bytes_behind_the_same_size_and_date_keep_both() {
    for at_the_source in [true, false] {
        let rig = Servers::stopped().await;
        let (volume, path) = match at_the_source {
            true => (&rig.src, "/f/a.txt"),
            false => (&rig.dst, "/to/f/a.txt"),
        };
        // The very last byte, so all of it has to be read.
        volume.replace_file_from_outside(&app_path_buf(path), b"/f/a.tx?".to_vec(), BEFORE);
        rig.assert_both_stay(&format!("at the source: {at_the_source}")).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_side_that_cannot_be_read_keeps_both() {
    let rig = Servers::stopped_with(|dst| {
        dst.failing_call_at(FaultyOp::OpenReadStream, "/to/f/a.txt", 1, denied("/to/f/a.txt"))
    })
    .await;
    rig.assert_both_stay("unreadable").await;
}

/// What the destination can't hold went with the original, so the summary says so, as for any other file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_the_destination_cannot_hold_is_told() {
    let rig = Servers::stopped_between(MetadataCaps::ALL, MetadataCaps::NONE, |volume| volume).await;
    let (_, done) = rig.move_the_rest().await;
    assert!(!stands(&rig.src, "/f/a.txt").await);
    let lost = done
        .metadata_left_behind
        .expect("❗ somebody has to hear of it")
        .classes;
    let attributes = lost
        .iter()
        .find(|lost| lost.class == LostMetadataClass::ExtendedAttributes);
    assert_eq!(attributes.map(|lost| lost.item_count), Some(1), "{lost:?}");
}

/// Tagged since its copy was made: no size, date, or byte shows that.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_attribute_that_only_the_original_on_a_server_wears_keeps_both() {
    let rig = Servers::stopped_between(MetadataCaps::ALL, MetadataCaps::ALL, |volume| volume).await;
    rig.src
        .set_carried_metadata(&app_path_buf("/f/a.txt"), wearing("second"));
    rig.assert_both_stay("another note").await;

    let rig = Servers::stopped_between(MetadataCaps::ALL, MetadataCaps::ALL, |volume| volume).await;
    let (_, done) = rig.move_the_rest().await;
    assert!(!stands(&rig.src, "/f/a.txt").await, "the control: {done:?}");
}

/// "Copy the rest" compares nothing and takes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_nobody_asked_a_move_to_finish_keeps_its_originals() {
    let rig = Servers::stopped().await;
    let route = Route {
        is_move: false,
        from: "src",
        to: "dst",
    };
    let sink = rig.journaled.keeping_rows();
    let picked = vec![app_path_buf("/f")];
    let skip = ConflictResolution::Skip;
    rig.journaled
        .transfer(route, picked, &app_path_buf("/to"), skip, sink)
        .await;
    assert!(rig.a_is_in_both().await && stands(&rig.src, "/f/b.txt").await);
}

/// The two folders of a stopped move on this computer's disk, so what stands there is real: `from/f/a.txt`
/// and `from/loose.txt` are in both places.
struct OnDisk {
    engine: TestOperations,
    dir: TestDir,
    before: Brought,
    kind: Engine,
    /// Loose items in `from` beside `f` and `loose.txt`.
    also_picked: Vec<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Engine {
    /// Two volumes, as from a mounted share to a disk.
    Volumes,
    /// The local engine, which stages.
    Local,
}

const ENGINES: [Engine; 2] = [Engine::Volumes, Engine::Local];

/// Long enough for a comparison to say how far it is before its end.
const SIZE: usize = 5 * 1024 * 1024;

/// Does something once a comparison got through its first bytes.
struct DuringTheComparison {
    inner: Arc<CollectorEventSink>,
    act: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl SinkDecorator for DuringTheComparison {
    fn inner(&self) -> &dyn OperationEventSink {
        &*self.inner
    }
    fn emit_progress(&self, event: WriteProgressEvent) {
        if event.phase == WriteOperationPhase::ComparingBoth
            && event.bytes_done > 0
            && let Some(act) = self.act.lock_ignore_poison().take()
        {
            act();
        }
        self.inner.emit_progress(event);
    }
}

impl OnDisk {
    fn new(kind: Engine) -> Self {
        let mut rig = Self {
            engine: TestOperations::with(|b| b),
            dir: TestDir::new("both-places"),
            before: Brought::default(),
            kind,
            also_picked: Vec::new(),
        };
        rig.engine.register_local_root();
        rig.in_both("from/f/a.txt", "to/f/a.txt");
        rig.in_both("from/loose.txt", "to/loose.txt");
        rig
    }

    /// Writes one file at `original` and its copy at `copy`, as a stopped move leaves them.
    fn in_both(&mut self, original: &str, copy: &str) {
        for path in [original, copy] {
            self.write(path, &vec![b'x'; SIZE]);
        }
        self.brought(original, copy);
    }

    fn brought(&mut self, original: &str, copy: &str) {
        let (original, copy) = (self.path(original), self.path(copy));
        self.before.note(&original, &copy);
        self.before.note_app(&app_path_of(&original), &app_path_of(&copy));
    }

    fn write(&self, path: &str, bytes: &[u8]) {
        let path = self.path(path);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("mkdir");
        std::fs::write(&path, bytes).expect("write");
        set_date(&path, BEFORE);
    }

    fn path(&self, path: &str) -> PathBuf {
        self.dir.join(path)
    }

    fn stands(&self, path: &str) -> bool {
        std::fs::symlink_metadata(self.path(path)).is_ok()
    }

    async fn move_the_rest(&self) -> Arc<CollectorEventSink> {
        self.move_the_rest_with(|_| {}).await
    }

    /// "Move the rest" of `f` and `loose.txt`, with `act` in the middle of the first comparison.
    async fn move_the_rest_with(
        &self,
        act: impl FnOnce(&crate::Operations) + Send + 'static,
    ) -> Arc<CollectorEventSink> {
        let state = Arc::new(self.engine.new_operation_state(Duration::ZERO));
        state
            .placed
            .before
            .set(Arc::new(self.before.clone()))
            .expect("a fresh state");
        let _registered = self.engine.register_state(OP, Arc::clone(&state));
        let inner = Arc::new(CollectorEventSink::new());
        let operations = crate::Operations::clone(&self.engine);
        let events = Arc::new(DuringTheComparison {
            inner: Arc::clone(&inner),
            act: Mutex::new(Some(Box::new(move || act(&operations)))),
        });
        let picked = ["f", "loose.txt"].iter().chain(&self.also_picked);
        let sources: Vec<PathBuf> = picked.map(|name| self.path("from").join(name)).collect();
        let id = OperationId::from_wire(OP);
        let ended = match self.kind {
            Engine::Local => {
                let config = WriteOperationConfig {
                    conflict_resolution: ConflictResolution::Skip,
                    ..WriteOperationConfig::default()
                };
                run_local_move_engine(true, &*events, OP, &state, &sources, &self.path("to"), &config)
            }
            Engine::Volumes => {
                let config = VolumeCopyConfig {
                    conflict_resolution: ConflictResolution::Skip,
                    progress_interval_ms: 0,
                    ..VolumeCopyConfig::default()
                };
                move_volumes_with_progress(
                    events,
                    &id,
                    &state,
                    scratch_disk_root(),
                    &sources.iter().map(|source| app_path_of(source)).collect::<Vec<_>>(),
                    scratch_disk_root(),
                    &app_path_of(&self.path("to")),
                    &config,
                )
                .await
                .map_err(|failure| failure.error)
            }
        };
        let is_cancelled = matches!(ended, Err(WriteOperationError::Cancelled { .. }));
        assert!(ended.is_ok() || is_cancelled, "{:?}: {ended:?}", self.kind);
        inner
    }

    /// `f/a.txt` stays in both places, and the other pair is finished.
    async fn assert_a_stays(&self, cell: &str) {
        self.assert_a_stays_after(cell, |_| {}).await;
    }

    async fn assert_a_stays_after(&self, cell: &str, act: impl FnOnce(&crate::Operations) + Send + 'static) {
        let cell = format!("{cell}, {:?}", self.kind);
        let events = self.move_the_rest_with(act).await;
        assert!(self.stands("from/f/a.txt"), "❗ {cell}: the original stays");
        assert!(self.stands("to/f/a.txt"), "❗ {cell}: its copy stays");
        let done = &events.complete.lock_ignore_poison()[0];
        assert_eq!(
            (done.files_skipped, done.files_brought_before),
            (1, 1),
            "{cell}: {done:?}"
        );
        assert!(
            !self.stands("from/loose.txt") && self.stands("to/loose.txt"),
            "{cell}: the control"
        );
    }
}

const OP: &str = "op-the-rest";

fn set_date(path: &Path, seconds: u64) {
    let file = std::fs::File::options().write(true).open(path).expect("it opens");
    let date = SystemTime::UNIX_EPOCH + Duration::from_secs(seconds);
    file.set_modified(date).expect("a date");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn on_a_disk_the_same_files_leave_and_their_folder_goes() {
    for kind in ENGINES {
        let rig = OnDisk::new(kind);

        let events = rig.move_the_rest().await;

        assert!(!rig.stands("from/f") && !rig.stands("from/loose.txt"), "❗ {kind:?}");
        assert!(rig.stands("to/f/a.txt") && rig.stands("to/loose.txt"), "❗ {kind:?}");
        let done = &events.complete.lock_ignore_poison()[0];
        assert_eq!((done.files_processed, done.files_skipped), (2, 0), "{kind:?}: {done:?}");
        let left = std::fs::read_dir(rig.path("to")).expect("lists").count();
        assert_eq!(left, 2, "{kind:?}: no scratch file stays");
        let last = events.source_items_done.lock_ignore_poison();
        for source in ["from/f", "from/loose.txt"] {
            let source = crate::wire_paths::engine_text(&rig.path(source));
            let verdict = last.iter().rfind(|event| event.source_path == source);
            assert!(verdict.is_some_and(|event| event.source_removed), "{kind:?}: {last:?}");
        }
    }
}

/// The bar moves by bytes, all the way.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_comparison_says_how_far_it_is() {
    for kind in ENGINES {
        let rig = OnDisk::new(kind);
        let events = rig.move_the_rest().await;
        let progress = events.progress.lock_ignore_poison();
        let comparing = progress
            .iter()
            .filter(|e| e.phase == WriteOperationPhase::ComparingBoth);
        let bytes: Vec<_> = comparing.map(|e| (e.bytes_done, e.bytes_total)).collect();
        let is_partway = |(done, total): &(u64, u64)| (1..SIZE as u64).contains(done) && total > done;
        assert!(bytes.iter().any(is_partway), "❗ {kind:?}: within a file: {bytes:?}");
        assert!(bytes.iter().any(|(done, total)| done == total), "{kind:?}: {bytes:?}");
        // The copy stage counted these files as skipped, which says nothing about reading them now.
        let mut comparing = progress
            .iter()
            .filter(|e| e.phase == WriteOperationPhase::ComparingBoth);
        assert!(
            comparing.any(|e| e.bytes_per_second.is_some_and(|speed| speed > 0)),
            "❗ {kind:?}: it says how fast it is"
        );
    }
}

/// A Cancel within a file leaves the bar where it was, and doesn't fill it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_canceled_comparison_never_looks_finished() {
    for kind in ENGINES {
        let rig = OnDisk::new(kind);
        let events = rig
            .move_the_rest_with(|operations| operations.cancel_write_operation(&OperationId::from_wire(OP), false))
            .await;
        let progress = events.progress.lock_ignore_poison();
        let compared = progress
            .iter()
            .filter(|e| e.phase == WriteOperationPhase::ComparingBoth);
        let files: Vec<_> = compared.map(|e| (e.files_done, e.bytes_done)).collect();
        assert!(
            !files.is_empty() && files.iter().all(|(done, _)| *done == 0),
            "❗ {kind:?}: {files:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_under_another_name_counts_as_the_copy() {
    for kind in ENGINES {
        let mut rig = OnDisk::new(kind);
        rig.write("from/f/b.txt", b"mine");
        rig.write("to/f/b.txt", b"someone else's");
        rig.write("to/f/b (1).txt", b"mine");
        rig.brought("from/f/b.txt", "to/f/b (1).txt");

        rig.move_the_rest().await;

        assert!(!rig.stands("from/f"), "❗ {kind:?}");
        let theirs = std::fs::read(rig.path("to/f/b.txt")).expect("it stands");
        assert_eq!(theirs, b"someone else's", "❗ {kind:?}");
        assert!(rig.stands("to/f/b (1).txt"), "❗ {kind:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn on_a_disk_one_other_byte_keeps_both() {
    for kind in ENGINES {
        for path in ["from/f/a.txt", "to/f/a.txt"] {
            let rig = OnDisk::new(kind);
            let mut bytes = vec![b'x'; SIZE];
            bytes[SIZE - 1] = b'y';
            rig.write(path, &bytes);
            rig.assert_a_stays(path).await;
        }
    }
}

/// Saved while the comparison ran, behind its back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_save_during_the_comparison_keeps_both() {
    for kind in ENGINES {
        for path in ["from/f/a.txt", "to/f/a.txt"] {
            let rig = OnDisk::new(kind);
            let saved = rig.path(path);
            let save = move |_: &crate::Operations| {
                use std::io::Write as _;
                let mut file = std::fs::File::options().write(true).open(&saved).expect("it opens");
                file.write_all(b"new")
                    .expect("a save, where the comparison was already");
                drop(file);
                // The old date again where the disk's change time tells, else a new one.
                set_date(&saved, BEFORE + if cfg!(unix) { 0 } else { 60 });
            };
            rig.assert_a_stays_after(&format!("{path} saved"), save).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_during_the_comparison_removes_nothing() {
    for kind in ENGINES {
        let rig = OnDisk::new(kind);

        let events = rig
            .move_the_rest_with(|engine| engine.cancel_write_operation(&OperationId::from_wire(OP), false))
            .await;

        for path in ["from/f/a.txt", "from/loose.txt", "to/f/a.txt", "to/loose.txt"] {
            assert!(rig.stands(path), "❗ {kind:?}: {path}");
        }
        assert_eq!(events.cancelled.lock_ignore_poison().len(), 1, "{kind:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hard_link_is_no_second_copy() {
    for kind in ENGINES {
        let rig = OnDisk::new(kind);
        std::fs::remove_file(rig.path("to/f/a.txt")).expect("it goes");
        std::fs::hard_link(rig.path("from/f/a.txt"), rig.path("to/f/a.txt")).expect("a hard link");
        rig.assert_a_stays("a hard link").await;
    }
}

/// ❗ "The copy" is the original by another route: taking it would take the only one.
#[cfg(unix)] // Making a symlink takes a privilege on Windows.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_is_no_second_copy() {
    use std::os::unix::fs::symlink;
    for kind in ENGINES {
        let rig = OnDisk::new(kind);
        std::fs::remove_dir_all(rig.path("to/f")).expect("it goes");
        symlink(rig.path("from/f"), rig.path("to/f")).expect("a link");
        rig.move_the_rest().await;
        let bytes = std::fs::read(rig.path("from/f/a.txt")).expect("❗ the folder is a link now, so it stays");
        assert_eq!(bytes.len(), SIZE, "{kind:?}");

        let rig = OnDisk::new(kind);
        std::fs::remove_file(rig.path("to/f/a.txt")).expect("it goes");
        symlink(rig.path("from/f/a.txt"), rig.path("to/f/a.txt")).expect("a link");
        rig.move_the_rest().await;
        let bytes = std::fs::read(rig.path("from/f/a.txt")).expect("❗ the copy is a link now, so it stays");
        assert_eq!(bytes.len(), SIZE, "{kind:?}");
    }
}

/// ❗ A move goes through a link to a folder and copies what's there, but what it leads to is nobody's
/// selection: the link goes, and its files stay.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_behind_a_link_to_a_folder_is_never_taken() {
    use std::os::unix::fs::symlink;
    for kind in ENGINES {
        let mut rig = OnDisk::new(kind);
        rig.in_both("elsewhere/x.txt", "to/f/link/x.txt");
        symlink(rig.path("elsewhere"), rig.path("from/f/link")).expect("a link");
        rig.brought("from/f/link/x.txt", "to/f/link/x.txt");
        rig.move_the_rest().await;
        assert!(rig.stands("elsewhere/x.txt"), "❗ {kind:?}: in a picked folder");

        let mut rig = OnDisk::new(kind);
        std::fs::rename(rig.path("from/f"), rig.path("elsewhere")).expect("it moves");
        symlink(rig.path("elsewhere"), rig.path("from/f")).expect("a link");
        rig.brought("from/f/a.txt", "to/f/a.txt");
        rig.move_the_rest().await;
        assert!(rig.stands("elsewhere/a.txt"), "❗ {kind:?}: the picked link itself");
    }
}

/// The folder turns into a link once the bytes were read.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_that_turns_into_a_link_during_the_comparison_keeps_the_original() {
    for kind in ENGINES {
        let rig = OnDisk::new(kind);
        let (from, to) = (rig.path("from/f"), rig.path("to/f"));
        rig.move_the_rest_with(move |_| {
            std::fs::remove_dir_all(&to).expect("it goes");
            std::os::unix::fs::symlink(&from, &to).expect("a link");
        })
        .await;
        assert!(std::fs::read(rig.path("from/f/a.txt")).is_ok(), "❗ {kind:?}");
    }
}

/// ❗ The same file by the same name, and yet not where the person picked it any more.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_that_moved_and_left_a_link_during_the_comparison_keeps_its_files() {
    for kind in ENGINES {
        let rig = OnDisk::new(kind);
        let (from, elsewhere) = (rig.path("from/f"), rig.path("elsewhere"));
        rig.move_the_rest_with(move |_| {
            std::fs::rename(&from, &elsewhere).expect("it moves");
            std::os::unix::fs::symlink(&elsewhere, &from).expect("a link");
        })
        .await;
        assert!(rig.stands("elsewhere/a.txt"), "❗ {kind:?}");
    }
}

/// One file that the disk answers to under two names.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_case_of_the_same_name_is_no_second_copy() {
    for kind in ENGINES {
        let mut rig = OnDisk::new(kind);
        if !rig.stands("FROM/F/A.TXT") {
            return; // A disk that tells the two apart.
        }
        rig.before = Brought::default();
        rig.brought("from/f/a.txt", "FROM/F/A.TXT");
        rig.move_the_rest().await;
        assert!(rig.stands("from/f/a.txt"), "❗ {kind:?}");
    }
}

/// Changed since the stopped move, so it's a clash like any other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_the_stopped_move_did_not_bring_is_never_compared() {
    for kind in ENGINES {
        let mut rig = OnDisk::new(kind);
        rig.before = Brought::default();
        let events = rig.move_the_rest().await;
        assert!(
            rig.stands("from/f/a.txt") && rig.stands("from/loose.txt"),
            "❗ {kind:?}"
        );
        let progress = events.progress.lock_ignore_poison();
        let compared = progress.iter().any(|e| e.phase == WriteOperationPhase::ComparingBoth);
        assert!(!compared, "{kind:?}");
    }
}

/// Makes a link at `original` that says `target`, and another at `copy`, as a stopped move leaves them.
#[cfg(unix)] // Making a symlink takes a privilege on Windows.
impl OnDisk {
    fn link_in_both(&mut self, original: &str, copy: &str, target: &Path) {
        for path in [original, copy] {
            let path = self.path(path);
            std::fs::create_dir_all(path.parent().expect("a folder")).expect("mkdir");
            std::os::unix::fs::symlink(target, path).expect("a link");
        }
        self.brought(original, copy);
    }

    fn leads_to(&self, path: &str) -> Option<PathBuf> {
        std::fs::read_link(self.path(path)).ok()
    }
}

/// ❗ The links go, and nothing behind them: neither a file, nor a folder, nor what's in it. Between a disk and a server
/// the walk takes them (`transfer/volume/merge_leaves.rs::take_landed_link`).
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_that_leads_to_the_same_place_as_its_copy_goes_and_what_is_behind_it_stays() {
    let mut rig = OnDisk::new(Engine::Local);
    rig.write("elsewhere/x.txt", b"behind");
    let targets = [
        ("z-folder", rig.path("elsewhere")),
        ("z-file", rig.path("elsewhere/x.txt")),
        ("z-gone", PathBuf::from("/nowhere/at/all")),
        // By its own text, as a move carries it.
        ("z-beside", PathBuf::from("a.txt")),
    ];
    for (name, target) in &targets {
        for at in ["", "f/"] {
            rig.link_in_both(&format!("from/{at}{name}"), &format!("to/{at}{name}"), target);
        }
        rig.also_picked.push(name);
    }

    let events = rig.move_the_rest().await;

    assert!(!rig.stands("from/f"), "❗ nothing keeps the folder");
    for (name, target) in &targets {
        assert!(!rig.stands(&format!("from/{name}")), "❗ {name}: a picked one");
        for at in ["", "f/"] {
            let landed = rig.leads_to(&format!("to/{at}{name}"));
            assert_eq!(landed.as_ref(), Some(target), "❗ {at}{name}");
        }
    }
    let behind = std::fs::read(rig.path("elsewhere/x.txt")).expect("❗ what's behind them stays");
    assert_eq!(behind, b"behind");
    let done = events.complete.lock_ignore_poison()[0].clone();
    assert_eq!((done.files_skipped, done.files_brought_before), (0, 0), "{done:?}");
}

/// ❗ Any doubt keeps the link, whenever it comes up.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_whose_copy_is_no_longer_its_copy_stays() {
    use std::os::unix::fs::symlink;
    type Change = fn(original: &Path, copy: &Path);
    let changes: [(&str, Change); 5] = [
        ("the copy leads elsewhere", |_, copy| {
            std::fs::remove_file(copy).expect("it goes");
            symlink("/somewhere/else", copy).expect("a link");
        }),
        ("the original leads elsewhere", |original, _| {
            std::fs::remove_file(original).expect("it goes");
            symlink("/somewhere/else", original).expect("a link");
        }),
        ("the copy is gone", |_, copy| {
            std::fs::remove_file(copy).expect("it goes")
        }),
        ("the copy is a file now", |_, copy| {
            std::fs::remove_file(copy).expect("it goes");
            std::fs::write(copy, "no link").expect("write");
        }),
        ("the original is a file now", |original, _| {
            std::fs::remove_file(original).expect("it goes");
            std::fs::write(original, "the only one").expect("write");
        }),
    ];
    for (cell, change) in changes {
        let mut rig = OnDisk::new(Engine::Local);
        // After `a.txt`, whose comparison is when it happens.
        rig.link_in_both("from/f/z", "to/f/z", Path::new("/some/place"));
        let (original, copy) = (rig.path("from/f/z"), rig.path("to/f/z"));
        rig.move_the_rest_with(move |_| change(&original, &copy)).await;
        assert!(rig.stands("from/f/z"), "❗ {cell}");
        assert!(!rig.stands("from/f/a.txt"), "{cell}: the control");
    }
}

/// ❗ "The other link" is the very same one, reached another way: taking it would take the only one.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_link_by_two_routes_is_no_second_link() {
    let mut rig = OnDisk::new(Engine::Local);
    rig.link_in_both("from/f/z", "to/f/z", Path::new("/some/place"));
    std::fs::remove_dir_all(rig.path("to/f")).expect("it goes");
    std::os::unix::fs::symlink(rig.path("from/f"), rig.path("to/f")).expect("a link");

    rig.move_the_rest().await;

    assert_eq!(rig.leads_to("from/f/z"), Some(PathBuf::from("/some/place")), "❗");

    // And while the files are compared.
    let mut rig = OnDisk::new(Engine::Local);
    rig.link_in_both("from/f/z", "to/f/z", Path::new("/some/place"));
    let (from, to) = (rig.path("from/f"), rig.path("to/f"));
    rig.move_the_rest_with(move |_| {
        std::fs::remove_dir_all(&to).expect("it goes");
        std::os::unix::fs::symlink(&from, &to).expect("a link");
    })
    .await;
    assert_eq!(rig.leads_to("from/f/z"), Some(PathBuf::from("/some/place")), "❗");
}
