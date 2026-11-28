//! A copy of a source whose exact length shows only at its end (a single
//! `.gz`), and what a known-length copy keeps doing beside it.
//!
//! The doubles: [`RecordingDest`] notes the length every write was declared
//! with; [`UnsizedSource`] serves an `InMemoryVolume`'s files as a compressed
//! file's decode would (no length, progress through "stored" bytes a quarter
//! their size), and counts its opens, so a test can tell one decode from two.
//! The end-to-end cells read a real `.gz` through `ArchiveVolume`.

use cmdr_fs::app_path;
use cmdr_fs::app_path::AppPath;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::super::transfer_driver::{LeafProgressLedger, ObservedProgress, SourceProgress};
use super::merge_ctx::CreatedPaths;
use super::preflight::SourceFileFacts;
use super::strategy::{WriteStaging, copy_single_path};

use super::transfer_error::PathedVolumeError;
use super::{copy_volumes_with_progress, forward_volume_methods};
use crate::event_sinks::{CollectorEventSink, OperationEventSink};
use crate::state::WriteOperationState;
use crate::testing::TestOperations;
use crate::types::{ConflictResolution, VolumeCopyConfig, WriteOperationPhase, WriteOperationType, WriteProgressEvent};
use cmdr_archive::ArchiveVolume;
use cmdr_archive::test_fixtures::{COMPRESSED_NOTES, COMPRESSED_TAIL, compressed_fixture};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, wait_until_async};
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{
    InMemoryVolume, StoredProgress, StreamLength, StreamWriteProgress, StreamWritten, Volume, VolumeError,
    VolumeReadStream, WriteMode,
};

/// A destination that notes the length each write was declared with.
struct RecordingDest {
    inner: Arc<InMemoryVolume>,
    declared: Mutex<Vec<StreamLength>>,
}

impl RecordingDest {
    fn over(inner: Arc<InMemoryVolume>) -> Arc<Self> {
        Arc::new(Self {
            inner,
            declared: Mutex::new(Vec::new()),
        })
    }

    fn declared(&self) -> Vec<StreamLength> {
        self.declared.lock_ignore_poison().clone()
    }
}

impl Volume for RecordingDest {
    forward_volume_methods!(
        inner => name,
        root,
        lane_key,
        list_directory,
        get_metadata,
        exists,
        is_directory,
        create_file,
        create_directory,
        create_directory_all,
        delete,
        rename,
        get_space_info,
        local_path,
        supports_streaming,
        supports_unknown_length_writes,
        supports_export,
        supports_local_fs_access,
        operations_are_local,
        max_concurrent_ops,
        create_directory_errors_on_existing_dir,
        scan_for_copy,
        scan_for_copy_batch,
        scan_for_conflicts,
        open_read_stream,
    );

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn write_from_stream<'a>(
        &'a self,
        dest: &'a AppPath,
        mode: WriteMode,
        length: StreamLength,
        stream: Box<dyn VolumeReadStream>,
        on_progress: &'a (dyn Fn(StreamWriteProgress) -> std::ops::ControlFlow<()> + Sync),
    ) -> Pin<Box<dyn Future<Output = Result<StreamWritten, VolumeError>> + Send + 'a>> {
        self.declared.lock_ignore_poison().push(length);
        self.inner.write_from_stream(dest, mode, length, stream, on_progress)
    }
}

const BYTES: &[u8] = b"a file whose length the source knows";

fn volume(name: &str) -> Arc<InMemoryVolume> {
    Arc::new(InMemoryVolume::new(name).with_space_info(10_000_000, 10_000_000))
}

/// A destination that takes a write of unknown length, as a disk does.
fn taking_unknown_lengths(name: &str) -> Arc<InMemoryVolume> {
    Arc::new(
        InMemoryVolume::new(name)
            .with_space_info(10_000_000, 10_000_000)
            .with_unknown_length_writes(),
    )
}

/// Copies `source_path` from `source` into `dest`'s `/inbox` under `config`,
/// and hands back the progress events it sent.
async fn copy_into_inbox(
    source: Arc<dyn Volume>,
    source_path: &Path,
    dest: Arc<dyn Volume>,
    config: &VolumeCopyConfig,
) -> Vec<WriteProgressEvent> {
    copy_all_into_inbox(source, &[source_path.to_path_buf()], dest, config).await
}

/// [`copy_into_inbox`] for several sources in one copy.
async fn copy_all_into_inbox(
    source: Arc<dyn Volume>,
    paths: &[PathBuf],
    dest: Arc<dyn Volume>,
    config: &VolumeCopyConfig,
) -> Vec<WriteProgressEvent> {
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    let events = Arc::new(CollectorEventSink::new());
    if !dest.exists(app_path!("/inbox")).await {
        dest.create_directory(app_path!("/inbox")).await.unwrap();
    }
    // No throttle: every tick is observable, a tiny fixture's included.
    let config = VolumeCopyConfig {
        progress_interval_ms: 0,
        ..config.clone()
    };
    copy_volumes_with_progress(
        Arc::clone(&events) as Arc<dyn OperationEventSink>,
        "op-unknown-len",
        &state,
        source,
        &crate::testing::app_paths_of(paths),
        dest,
        &crate::testing::app_path_of(Path::new("/inbox")),
        &config,
    )
    .await
    .expect("the copy lands");
    events.progress.lock_ignore_poison().clone()
}

/// [`copy_into_inbox`] for `/log.txt`, with the default config.
async fn copy_log(source: Arc<dyn Volume>, dest: Arc<dyn Volume>) -> Vec<WriteProgressEvent> {
    copy_into_inbox(source, Path::new("/log.txt"), dest, &VolumeCopyConfig::default()).await
}

fn copying(events: &[WriteProgressEvent]) -> Vec<&WriteProgressEvent> {
    events
        .iter()
        .filter(|event| event.phase == WriteOperationPhase::Copying)
        .collect()
}

fn assert_never_steps_back(events: &[&WriteProgressEvent]) {
    assert!(
        events.windows(2).all(|pair| pair[0].bytes_done <= pair[1].bytes_done),
        "the bar never steps back: {events:?}"
    );
}

async fn read_back(volume: &dyn Volume, path: &AppPath) -> Vec<u8> {
    let mut stream = volume.open_read_stream(path).await.expect("landed");
    let mut out = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        out.extend_from_slice(&chunk.expect("reads"));
    }
    out
}

/// A source that knows its length declares exactly that to the destination,
/// which is what holds it to the length (`source_reads.rs`).
#[tokio::test]
async fn a_known_length_source_declares_its_exact_length() {
    let source = volume("Source");
    source.create_file(app_path!("/log.txt"), BYTES).await.unwrap();
    let dest = RecordingDest::over(volume("Dest"));

    copy_log(source, Arc::clone(&dest) as Arc<dyn Volume>).await;

    assert_eq!(dest.declared(), vec![StreamLength::Known(BYTES.len() as u64)]);
}

/// A known-length copy's bar fills against its exact total, never steps back,
/// and ends on it. It's no estimate, and says so by saying nothing.
#[tokio::test]
async fn a_known_length_copy_reports_progress_against_its_exact_total() {
    let source = volume("Source");
    source.create_file(app_path!("/log.txt"), BYTES).await.unwrap();

    let events = copy_log(source, volume("Dest")).await;

    let copying = copying(&events);
    assert!(!copying.is_empty(), "a copy reports its progress");
    let total = BYTES.len() as u64;
    assert!(copying.iter().all(|event| event.bytes_total == total), "{copying:?}");
    assert_never_steps_back(&copying);
    assert_eq!(copying.last().map(|event| event.bytes_done), Some(total));
    assert!(copying.iter().all(|event| event.size_estimate.is_none()), "{copying:?}");
}

// ── A real `.gz`, end to end ─────────────────────────────────────────

/// A gzip of two members: its decoded length shows only at its end.
const GZ: &str = "two-members.txt.gz";

/// `fixture` on disk as `both.txt.gz`, browsed as a folder holding `notes.txt`.
/// The dir is returned so it outlives the volume.
fn gz_source() -> (TestDir, PathBuf, Arc<dyn Volume>) {
    compressed_source("both.txt.gz", GZ)
}

/// `fixture` on disk as `outer_name`, browsed as the folder holding its one file.
fn compressed_source(outer_name: &str, fixture: &str) -> (TestDir, PathBuf, Arc<dyn Volume>) {
    let dir = TestDir::new("unknown-length-copy");
    let path = dir.join(outer_name);
    std::fs::write(&path, compressed_fixture(fixture)).expect("write the fixture");
    let parent: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("parent").with_local_fs_access());
    let format = cmdr_archive::format_for_name(outer_name).expect("a compressed suffix");
    let volume: Arc<dyn Volume> = Arc::new(ArchiveVolume::new(parent, path.clone(), format, VolumeHost::detached()));
    (dir, path, volume)
}

fn decoded() -> Vec<u8> {
    [COMPRESSED_NOTES, COMPRESSED_TAIL].concat()
}

/// Into a destination that takes an unknown length, the `.gz` decodes ONCE and
/// streams as it decodes: the write is declared `Unknown`, ❌ never a measured
/// length, which would have taken a second decode.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_gz_copies_in_one_decode_into_a_destination_that_takes_an_unknown_length() {
    let (_dir, archive, source) = gz_source();
    let inner = taking_unknown_lengths("Dest");
    let dest = RecordingDest::over(Arc::clone(&inner));

    let events = copy_into_inbox(
        source,
        &archive.join("notes.txt"),
        Arc::clone(&dest) as Arc<dyn Volume>,
        &VolumeCopyConfig::default(),
    )
    .await;

    assert_eq!(dest.declared(), vec![StreamLength::Unknown]);
    assert_eq!(read_back(&*inner, app_path!("/inbox/notes.txt")).await, decoded());
    let copying = copying(&events);
    let compressed = compressed_fixture(GZ).len() as u64;
    // The bar runs on the compressed file, whose size IS known (from its open
    // on; the first event, before it, has no total yet), and ends on it.
    assert!(
        copying.iter().skip(1).all(|event| event.bytes_total == compressed),
        "{copying:?}"
    );
    assert_never_steps_back(&copying);
    assert_eq!(copying.last().map(|event| event.bytes_done), Some(compressed));
    // Every event says it's an estimate, and the bytes written are shown as
    // they are, ending on the decoded file's exact size.
    assert!(copying.iter().all(|event| event.size_estimate.is_some()), "{copying:?}");
    let last = copying
        .last()
        .and_then(|event| event.size_estimate)
        .expect("an estimate");
    assert_eq!(last.bytes_written, decoded().len() as u64);
    assert_eq!(last.bytes_total, Some(decoded().len() as u64));
    assert!(last.exact, "read to its end, the size is no estimate any more");
}

/// A `.zst` written by `zstd -k` records its first frame's size, which the
/// listing shows but nothing promises: the scan counts it as nothing, like any
/// file of unknown length, so the bar still ends full and the size estimate
/// lands on the decoded size, ❌ never that header size added on top of what
/// was written (regression: the bar stopped at the stored bytes' share, and the
/// size read twice the file).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_zst_with_a_header_size_ends_its_bar_full_and_its_size_exact() {
    let (_dir, archive, source) = compressed_source("notes.txt.zst", "notes.txt.zst");

    let events = copy_into_inbox(
        source,
        &archive.join("notes.txt"),
        taking_unknown_lengths("Dest"),
        &VolumeCopyConfig::default(),
    )
    .await;

    let copying = copying(&events);
    let last = copying.last().expect("a copy reports its progress");
    assert_eq!(last.bytes_done, last.bytes_total, "the bar ends full: {copying:?}");
    let estimate = last.size_estimate.expect("an estimate");
    assert_eq!(estimate.bytes_total, Some(COMPRESSED_NOTES.len() as u64), "{copying:?}");
}

/// A destination that needs the length before it starts (MTP's object info)
/// gets it measured first: two passes over the compressed bytes, the bar
/// filling across both, and the copy declared at exactly what the measure
/// counted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_destination_that_needs_the_length_gets_it_measured_first() {
    let (_dir, archive, source) = gz_source();
    let inner = volume("Dest");
    let dest = RecordingDest::over(Arc::clone(&inner));

    let events = copy_into_inbox(
        source,
        &archive.join("notes.txt"),
        Arc::clone(&dest) as Arc<dyn Volume>,
        &VolumeCopyConfig::default(),
    )
    .await;

    assert_eq!(dest.declared(), vec![StreamLength::Known(decoded().len() as u64)]);
    assert_eq!(read_back(&*inner, app_path!("/inbox/notes.txt")).await, decoded());
    let copying = copying(&events);
    let compressed = compressed_fixture(GZ).len() as u64;
    assert!(
        copying.iter().skip(1).all(|event| event.bytes_total == 2 * compressed),
        "{copying:?}"
    );
    assert_never_steps_back(&copying);
    assert_eq!(copying.last().map(|event| event.bytes_done), Some(2 * compressed));
    // The measure moved the bar before a byte was written.
    assert!(
        copying.iter().any(
            |event| event.bytes_done > 0 && event.size_estimate.is_some_and(|estimate| estimate.bytes_written == 0)
        ),
        "{copying:?}"
    );
}

/// "Overwrite smaller" can't compare a size nobody has: the existing file
/// stays, ❌ never replaced on a `0` the scan counted the unknown as.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overwrite_smaller_keeps_the_existing_file_against_an_unknown_length() {
    let (_dir, archive, source) = gz_source();
    let dest = taking_unknown_lengths("Dest");
    dest.create_directory(app_path!("/inbox")).await.unwrap();
    dest.create_file(app_path!("/inbox/notes.txt"), b"mine").await.unwrap();
    let config = VolumeCopyConfig {
        conflict_resolution: ConflictResolution::OverwriteSmaller,
        ..VolumeCopyConfig::default()
    };

    copy_into_inbox(
        source,
        &archive.join("notes.txt"),
        Arc::clone(&dest) as Arc<dyn Volume>,
        &config,
    )
    .await;

    assert_eq!(read_back(&*dest, app_path!("/inbox/notes.txt")).await, b"mine");
}

// ── A double, for what a tiny fixture can't show ─────────────────────

/// The double's "compressed" size: a quarter of the decoded one.
const STORED_RATIO: u64 = 4;
/// Four chunks' worth of the in-memory stream (64 KiB each), the last short.
const LEN: usize = 3 * 64 * 1024 + 1_000;

/// An `InMemoryVolume`'s files, served as a compressed file's decode would be.
struct UnsizedSource {
    inner: Arc<InMemoryVolume>,
    opens: AtomicUsize,
    /// Each chunk waits for a permit, when set.
    gate: Option<Arc<tokio::sync::Semaphore>>,
    /// The second open serves this many extra bytes: the file changed between
    /// the measure and the copy.
    grows_by: usize,
    /// Every chunk past this many fails, as a corrupt stream does late.
    fails_after: Option<usize>,
}

impl UnsizedSource {
    async fn holding(bytes: &[u8]) -> Self {
        let inner = volume("Source");
        inner.create_file(app_path!("/log.txt"), bytes).await.unwrap();
        Self {
            inner,
            opens: AtomicUsize::new(0),
            gate: None,
            grows_by: 0,
            fails_after: None,
        }
    }

    fn opens(&self) -> usize {
        self.opens.load(Ordering::SeqCst)
    }
}

impl Volume for UnsizedSource {
    forward_volume_methods!(
        inner => name,
        root,
        list_directory,
        get_metadata,
        exists,
        is_directory,
        supports_streaming,
        supports_export,
        max_concurrent_ops,
        operations_are_local,
    );

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    /// The unsized file counts as nothing, as a compressed file's scan does;
    /// every other file as itself.
    fn scan_for_copy<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<cmdr_fs::volume::CopyScanResult, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let mut scan = self.inner.scan_for_copy(path).await?;
            if is_unsized(path) {
                scan.total_bytes = 0;
                scan.dedup_bytes = 0;
            }
            Ok(scan)
        })
    }

    fn open_read_stream<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            if !is_unsized(path) {
                return self.inner.open_read_stream(path).await;
            }
            let open = self.opens.fetch_add(1, Ordering::SeqCst) + 1;
            let inner = self.inner.open_read_stream(path).await?;
            let len = inner.total_size().known().expect("an in-memory file knows its length");
            Ok(Box::new(UnsizedStream {
                inner,
                stored: len.div_ceil(STORED_RATIO),
                len,
                gate: self.gate.clone(),
                tail: if open > 1 {
                    vec![b'+'; self.grows_by]
                } else {
                    Vec::new()
                },
                fails_after: self.fails_after,
                chunks: 0,
            }) as Box<dyn VolumeReadStream>)
        })
    }

    fn unknown_length_files<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = usize> + Send + 'a>> {
        Box::pin(async move { usize::from(is_unsized(path)) })
    }
}

/// The one file [`UnsizedSource`] serves without a length.
fn is_unsized(path: &AppPath) -> bool {
    path == app_path!("/log.txt")
}

struct UnsizedStream {
    inner: Box<dyn VolumeReadStream>,
    stored: u64,
    len: u64,
    gate: Option<Arc<tokio::sync::Semaphore>>,
    /// Served after the inner stream ends.
    tail: Vec<u8>,
    fails_after: Option<usize>,
    chunks: usize,
}

impl VolumeReadStream for UnsizedStream {
    fn next_chunk(&mut self) -> Pin<Box<dyn Future<Output = Option<Result<Vec<u8>, VolumeError>>> + Send + '_>> {
        Box::pin(async move {
            if let Some(gate) = &self.gate {
                gate.acquire().await.expect("the gate stays open").forget();
            }
            self.chunks += 1;
            if self.fails_after.is_some_and(|after| self.chunks > after) {
                return Some(Err(VolumeError::IoError {
                    message: "the stream is corrupt".into(),
                    raw_os_error: None,
                }));
            }
            match self.inner.next_chunk().await {
                None if !self.tail.is_empty() => Some(Ok(std::mem::take(&mut self.tail))),
                other => other,
            }
        })
    }

    fn total_size(&self) -> StreamLength {
        StreamLength::Unknown
    }

    fn bytes_read(&self) -> u64 {
        self.inner.bytes_read()
    }

    fn modified_at(&self) -> Option<std::time::SystemTime> {
        None
    }

    fn stored_progress(&self) -> Option<StoredProgress> {
        Some(StoredProgress {
            read: self.inner.bytes_read() * self.stored / self.len,
            total: self.stored,
        })
    }
}

fn pattern() -> Vec<u8> {
    (0..LEN).map(|i| (i % 251) as u8).collect()
}

/// A source view onto a collector, for a cell driving `copy_single_path`.
fn collected(state: &Arc<WriteOperationState>, events: &Arc<CollectorEventSink>) -> Arc<SourceProgress> {
    let ledger = LeafProgressLedger::new(
        Arc::clone(events) as Arc<dyn OperationEventSink>,
        Arc::clone(state),
        "op-unsized".to_owned(),
        WriteOperationType::Copy,
        Arc::new(AtomicUsize::new(0)),
        1,
        0,
        Duration::ZERO,
    );
    ledger.expect_unknown_length_files([(app_path!("/log.txt").to_owned(), 1)]);
    ledger.for_source(
        app_path!("/log.txt"),
        Arc::new(Mutex::new(crate::rt::now() - Duration::from_secs(1))),
    )
}

async fn copy_log_file(
    source: &Arc<dyn Volume>,
    dest: &Arc<dyn Volume>,
    state: &Arc<WriteOperationState>,
    progress: &Arc<SourceProgress>,
) -> Result<u64, PathedVolumeError> {
    copy_single_path(
        source,
        app_path!("/log.txt"),
        Some(false),
        SourceFileFacts::default(),
        dest,
        app_path!("/log.txt"),
        state,
        &CreatedPaths::default(),
        progress,
        None,
        WriteStaging::Stage,
    )
    .await
}

/// Many chunks in one decode: the bar climbs through the stored bytes, the size
/// estimate climbs toward the real one, and lands on it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_bar_climbs_through_the_stored_bytes_and_the_estimate_converges() {
    let source = Arc::new(UnsizedSource::holding(&pattern()).await);
    let dest: Arc<dyn Volume> = taking_unknown_lengths("Dest");
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    let events = Arc::new(CollectorEventSink::new());

    let bytes = copy_log_file(
        &(Arc::clone(&source) as Arc<dyn Volume>),
        &dest,
        &state,
        &collected(&state, &events),
    )
    .await
    .expect("lands");

    assert_eq!(bytes, LEN as u64);
    assert_eq!(source.opens(), 1, "one decode");
    assert_eq!(read_back(&*dest, app_path!("/log.txt")).await, pattern());
    let progress = events.progress.lock_ignore_poison().clone();
    let progress: Vec<&WriteProgressEvent> = progress.iter().collect();
    let stored = (LEN as u64).div_ceil(STORED_RATIO);
    assert!(progress.len() >= 4, "a tick per chunk: {progress:?}");
    assert_never_steps_back(&progress);
    assert!(progress.iter().all(|event| event.bytes_total == stored), "{progress:?}");
    let midway = progress
        .iter()
        .find(|event| event.bytes_done > 0 && event.bytes_done < stored)
        .expect("a tick partway");
    let estimate = midway.size_estimate.expect("an estimate");
    assert!(estimate.bytes_written > 0 && estimate.bytes_written < LEN as u64);
    assert!(!estimate.exact, "partway, it IS an estimate");
    assert!(
        estimate
            .bytes_total
            .is_some_and(|total| total >= estimate.bytes_written)
    );
    let last = progress
        .last()
        .and_then(|event| event.size_estimate)
        .expect("an estimate");
    assert_eq!((last.bytes_written, last.bytes_total), (LEN as u64, Some(LEN as u64)));
    assert!(last.exact);
}

/// A file that changed between the measure and the copy fails as the changed
/// source it is, and nothing lands: the copy is held to what the measure
/// counted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_changes_between_the_measure_and_the_copy_lands_nothing() {
    let mut source = UnsizedSource::holding(&pattern()).await;
    source.grows_by = 10;
    let source: Arc<dyn Volume> = Arc::new(source);
    let dest = volume("Dest");
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));

    let result = copy_log_file(
        &source,
        &(Arc::clone(&dest) as Arc<dyn Volume>),
        &state,
        &LeafProgressLedger::silent_source(Arc::clone(&state)),
    )
    .await;

    assert!(
        matches!(
            &result,
            Err(PathedVolumeError {
                error: VolumeError::SourceChanged(_),
                ..
            })
        ),
        "{result:?}"
    );
    let left = dest.list_directory(app_path!("/"), None).await.unwrap();
    assert!(left.is_empty(), "no file and no staged temp: {left:?}");
}

/// A decode that fails late (a corrupt tail) fails the file, and the partial
/// goes with its temp: nothing lands under the real name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_decode_that_fails_late_lands_nothing() {
    let mut source = UnsizedSource::holding(&pattern()).await;
    source.fails_after = Some(2);
    let source: Arc<dyn Volume> = Arc::new(source);
    let dest = taking_unknown_lengths("Dest");
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));

    let result = copy_log_file(
        &source,
        &(Arc::clone(&dest) as Arc<dyn Volume>),
        &state,
        &LeafProgressLedger::silent_source(Arc::clone(&state)),
    )
    .await;

    assert!(result.is_err(), "a corrupt stream fails the copy: {result:?}");
    let left = dest.list_directory(app_path!("/"), None).await.unwrap();
    assert!(left.is_empty(), "no file and no staged temp: {left:?}");
}

/// The measuring pass parks on a pause like a write does, and the copy carries
/// on from there once resumed, without measuring again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pause_parks_the_measuring_pass() {
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let mut source = UnsizedSource::holding(&pattern()).await;
    source.gate = Some(Arc::clone(&gate));
    let source = Arc::new(source);
    let dest = volume("Dest");
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    let observed = ObservedProgress::new(&state, "observed-measure");
    let seen = Arc::clone(&observed.bytes);

    let op = {
        let (source, dest, state) = (
            Arc::clone(&source) as Arc<dyn Volume>,
            Arc::clone(&dest) as Arc<dyn Volume>,
            Arc::clone(&state),
        );
        let progress = Arc::clone(&observed.source);
        tokio::spawn(async move { copy_log_file(&source, &dest, &state, &progress).await })
    };
    gate.add_permits(1);
    wait_until_async(Duration::from_secs(10), "the measure to move the bar", || {
        seen.load(Ordering::SeqCst) > 0
    })
    .await;
    state.pause_gate.pause();
    gate.add_permits(64);
    let frozen =
        crate::test_support::park_holds_at(|| seen.load(Ordering::SeqCst), "a paused measure stops advancing").await;
    let stored = (LEN as u64).div_ceil(STORED_RATIO);
    assert!(frozen < stored, "parked inside the measuring pass, at {frozen}");
    assert_eq!(source.opens(), 1, "still measuring");
    assert!(!op.is_finished());

    state.pause_gate.resume();
    let bytes = tokio::time::timeout(Duration::from_secs(10), op)
        .await
        .expect("a resumed copy completes")
        .expect("no panic")
        .expect("lands");
    assert_eq!(bytes, LEN as u64);
    assert_eq!(source.opens(), 2, "one measure, one copy");
    assert_eq!(read_back(&*dest, app_path!("/log.txt")).await, pattern());
}

/// A Cancel ends the measuring pass within a chunk, and nothing lands.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_ends_the_measuring_pass() {
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let mut source = UnsizedSource::holding(&pattern()).await;
    source.gate = Some(Arc::clone(&gate));
    let source = Arc::new(source);
    let dest = volume("Dest");
    let engine = TestOperations::new();
    let registered = engine.register_state(
        "op-measure-cancel",
        Arc::new(engine.new_operation_state(Duration::ZERO)),
    );
    let state = Arc::clone(registered.state());
    let observed = ObservedProgress::new(&state, "observed-measure-cancel");
    let seen = Arc::clone(&observed.bytes);

    let op = {
        let (source, dest, state) = (
            Arc::clone(&source) as Arc<dyn Volume>,
            Arc::clone(&dest) as Arc<dyn Volume>,
            Arc::clone(&state),
        );
        let progress = Arc::clone(&observed.source);
        tokio::spawn(async move { copy_log_file(&source, &dest, &state, &progress).await })
    };
    gate.add_permits(1);
    wait_until_async(Duration::from_secs(10), "the measure to move the bar", || {
        seen.load(Ordering::SeqCst) > 0
    })
    .await;
    engine.cancel_write_operation(registered.id(), false);
    gate.add_permits(64);

    let result = tokio::time::timeout(Duration::from_secs(10), op)
        .await
        .expect("a cancel ends the measure")
        .expect("no panic");
    assert!(
        matches!(
            &result,
            Err(PathedVolumeError {
                error: VolumeError::Cancelled(_),
                ..
            })
        ),
        "{result:?}"
    );
    assert_eq!(source.opens(), 1, "the copy never started");
    let left = dest.list_directory(app_path!("/"), None).await.unwrap();
    assert!(left.is_empty(), "nothing lands: {left:?}");
}

// ── Once no file of unknown length is left ───────────────────────────

/// Copies the unsized `/log.txt` and `others` into an inbox that already holds
/// a `log.txt`, under Skip, and hands back the progress events.
async fn copy_skipping_the_unsized_file(others: &[&str]) -> Vec<WriteProgressEvent> {
    let source = UnsizedSource::holding(&pattern()).await;
    let mut paths = vec![PathBuf::from("/log.txt")];
    for other in others {
        let path = AppPath::from_normalized(other).expect("a canonical path");
        source.inner.create_file(path, BYTES).await.unwrap();
        paths.push(PathBuf::from(other));
    }
    let dest = taking_unknown_lengths("Dest");
    dest.create_directory(app_path!("/inbox")).await.unwrap();
    dest.create_file(app_path!("/inbox/log.txt"), b"mine").await.unwrap();
    let config = VolumeCopyConfig {
        conflict_resolution: ConflictResolution::Skip,
        ..VolumeCopyConfig::default()
    };
    copy_all_into_inbox(Arc::new(source), &paths, dest, &config).await
}

/// A skipped file of unknown length leaves no estimate behind: the rest of the
/// copy reads as the exact copy it is, with no estimate note, on both drivers
/// (two sources run serially, three concurrently).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_skipped_file_of_unknown_length_leaves_no_estimate_behind() {
    for others in [&["/a.txt"][..], &["/a.txt", "/b.txt", "/c.txt"][..]] {
        let events = copy_skipping_the_unsized_file(others).await;
        let copying = copying(&events);
        let last = copying.last().expect("a copy reports its progress");
        assert_eq!(last.size_estimate, None, "{others:?}: {copying:?}");
        assert_eq!(last.bytes_done, last.bytes_total, "{others:?}: {copying:?}");
    }
}
