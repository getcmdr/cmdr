//! What the batch hands out and when it steps aside: each file once, in archive
//! order from one pass; a retry, a file the pass went by, and an unbatched path
//! all read the usual way.

use std::collections::HashMap;
use std::io::Write;

use cmdr_archive::{ArchiveFormat, ArchiveVolume, TarCodec};
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{ExtractStep, InMemoryVolume, SequentialExtract, Volume, VolumeReadStream};

use super::*;
use crate::transfer::transfer_driver::SourceLeaves;

/// An archive volume over a `.tar.gz` of `a.txt`, `b.txt`, `c.txt` (in that
/// order), the batch over all three, and the paths.
fn batch() -> (TestDir, Arc<SequentialBatch>, Vec<AppPathBuf>) {
    let mut builder = ::tar::Builder::new(Vec::new());
    for (name, data) in [("a.txt", b"alpha"), ("b.txt", b"bravo"), ("c.txt", b"charl")] {
        let mut header = ::tar::Header::new_ustar();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, name, &data[..]).expect("append");
    }
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&builder.into_inner().expect("tar")).expect("gzip");
    let dir = TestDir::new("seq-batch-unit");
    let archive = dir.join("set.tar.gz");
    std::fs::write(&archive, gz.finish().expect("gzip")).expect("write");
    let volume: Arc<dyn Volume> = Arc::new(ArchiveVolume::new_at(
        Arc::new(InMemoryVolume::new("parent").with_local_fs_access()),
        crate::testing::app_path_of(&archive),
        ArchiveFormat::Tar(TarCodec::Gzip),
        VolumeHost::detached(),
    ));
    let paths: Vec<AppPathBuf> = ["a.txt", "b.txt", "c.txt"]
        .iter()
        .map(|name| crate::testing::app_path_of(&archive.join(name)))
        .collect();
    let hints: HashMap<AppPathBuf, SourceHint> = paths
        .iter()
        .map(|path| {
            // allowed-hand-rolled-fixture: the batch reads only `is_directory` and `size`; the copy-level cells take real hints.
            let hint = SourceHint {
                is_directory: false,
                size: Some(5),
                leaves: SourceLeaves::one(0),
                modified_at: None,
                created_at: None,
            };
            (path.clone(), hint)
        })
        .collect();
    let batch = SequentialBatch::for_sources(&volume, &paths, &hints).expect("three files batch");
    (dir, batch, paths)
}

async fn drain(mut stream: Box<dyn VolumeReadStream>) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        out.extend_from_slice(&chunk.expect("chunk"));
    }
    out
}

fn state() -> Arc<WriteOperationState> {
    let engine = crate::testing::TestOperations::new();
    Arc::new(engine.new_operation_state(std::time::Duration::from_millis(50)))
}

fn stream_of(taken: Taken) -> Box<dyn VolumeReadStream> {
    match taken {
        Taken::Stream(stream) => stream,
        Taken::ReadAlone | Taken::Stopped => panic!("not from the pass"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_file_comes_once_from_the_pass_and_a_retry_reads_alone() {
    let (_dir, batch, paths) = batch();
    let state = state();
    for (path, want) in paths.iter().zip([b"alpha", b"bravo", b"charl"]) {
        let stream = stream_of(batch.take(path, &state).await);
        assert_eq!(drain(stream).await, want);
    }
    assert!(
        matches!(batch.take(&paths[1], &state).await, Taken::ReadAlone),
        "a retry reads the usual way"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_the_pass_went_by_reads_alone() {
    let (_dir, batch, paths) = batch();
    let state = state();
    let c = stream_of(batch.take(&paths[2], &state).await);
    assert_eq!(drain(c).await, b"charl");
    assert!(
        matches!(batch.take(&paths[0], &state).await, Taken::ReadAlone),
        "a came before c: read alone"
    );
}

/// An archive volume whose one-pass extract stops the copy after `stop_after`
/// drained chunks, counting every step taken after that.
struct StopsMidDrain {
    inner: Arc<dyn Volume>,
    state: Arc<WriteOperationState>,
    stop_after: usize,
    steps_after_stop: Arc<std::sync::atomic::AtomicUsize>,
}

impl Volume for StopsMidDrain {
    crate::forward_volume_methods!(inner =>
        name, root, list_directory, get_metadata, exists, is_directory, get_space_info, supports_streaming,
        max_concurrent_ops, scan_for_copy, open_read_stream, metadata_caps, folder_metadata,
    );

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn extraction_is_sequential(&self, path: &AppPath) -> bool {
        self.inner.extraction_is_sequential(path)
    }

    fn open_sequential_extract<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
    ) -> std::pin::Pin<
        Box<dyn Future<Output = Result<Box<dyn SequentialExtract>, cmdr_fs::volume::VolumeError>> + Send + 'a>,
    > {
        Box::pin(async move {
            let inner = self.inner.open_sequential_extract(paths).await?;
            let extract: Box<dyn SequentialExtract> = Box::new(StoppingExtract {
                inner,
                state: Arc::clone(&self.state),
                drained: 0,
                stop_after: self.stop_after,
                steps_after_stop: Arc::clone(&self.steps_after_stop),
            });
            Ok(extract)
        })
    }
}

struct StoppingExtract {
    inner: Box<dyn SequentialExtract>,
    state: Arc<WriteOperationState>,
    drained: usize,
    stop_after: usize,
    steps_after_stop: Arc<std::sync::atomic::AtomicUsize>,
}

impl SequentialExtract for StoppingExtract {
    fn step(
        &mut self,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<ExtractStep, cmdr_fs::volume::VolumeError>> + Send + '_>> {
        Box::pin(async move {
            if self.drained >= self.stop_after {
                self.steps_after_stop.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            let step = self.inner.step().await?;
            if step == ExtractStep::Draining {
                self.drained += 1;
                if self.drained == self.stop_after {
                    // What a cancel does to the work: `stop_work` fires.
                    self.state.stop_work_after_failure();
                }
            }
            Ok(step)
        })
    }

    fn current_stream(&self) -> Box<dyn VolumeReadStream> {
        self.inner.current_stream()
    }
}

/// A file behind 8 MB of solid prefix the batch passes (a file before it was
/// skipped on a conflict, so nobody asks for it): the drain is unavoidable, and
/// a cancel during it stops the take within a chunk, ❌ never at the next file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_during_a_solid_drain_stops_within_a_chunk() {
    let dir = TestDir::new("seq-batch-drain");
    let archive = dir.join("prefix.rar");
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../cmdr-archive/test-fixtures/rar");
    std::fs::copy(fixtures.join("cmdr5_solid_prefix.rar"), &archive).expect("copy the fixture");
    let state = state();
    let steps_after_stop = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let volume: Arc<dyn Volume> = Arc::new(StopsMidDrain {
        inner: Arc::new(ArchiveVolume::new_at(
            Arc::new(InMemoryVolume::new("parent").with_local_fs_access()),
            crate::testing::app_path_of(&archive),
            ArchiveFormat::Rar,
            VolumeHost::detached(),
        )),
        state: Arc::clone(&state),
        stop_after: 3,
        steps_after_stop: Arc::clone(&steps_after_stop),
    });
    let paths: Vec<AppPathBuf> = ["big_notes.txt", "want/notes.txt"]
        .iter()
        .map(|name| crate::testing::app_path_of(&archive.join(name)))
        .collect();
    let hints: HashMap<AppPathBuf, SourceHint> = paths
        .iter()
        .map(|path| {
            // allowed-hand-rolled-fixture: the batch reads only `is_directory` and `size`; the copy-level cells take real hints.
            let hint = SourceHint {
                is_directory: false,
                size: Some(1),
                leaves: SourceLeaves::one(0),
                modified_at: None,
                created_at: None,
            };
            (path.clone(), hint)
        })
        .collect();
    let batch = SequentialBatch::for_sources(&volume, &paths, &hints).expect("two files batch");
    assert!(matches!(batch.take(&paths[1], &state).await, Taken::Stopped));
    assert_eq!(
        steps_after_stop.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "stopped on the drained chunk that saw the cancel"
    );
}

#[test]
fn fewer_than_two_known_files_form_no_batch() {
    let volume: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("plain"));
    let path = crate::testing::app_path_of(std::path::Path::new("/x.txt"));
    // allowed-hand-rolled-fixture: the batch reads only `is_directory` and `size`; the copy-level cells take real hints.
    let hint = SourceHint {
        is_directory: false,
        size: Some(1),
        leaves: SourceLeaves::one(0),
        modified_at: None,
        created_at: None,
    };
    let hints = HashMap::from([(path.clone(), hint)]);
    assert!(SequentialBatch::for_sources(&volume, &[path.clone(), path], &hints).is_none());
}
