//! A stop reaches a copy whose archive has gone quiet: its decoder is at work and
//! hands out nothing, the way a crafted archive's can for hours. Each cell hangs (and
//! the test runner's time limit fails it) if the engine waits for the next chunk.

use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use cmdr_archive::{ArchiveFormat, ArchiveVolume, TarCodec};
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{InMemoryVolume, StreamLength};

use super::super::merge_ctx::CreatedPaths;
use super::super::preflight::SourceFileFacts;
use super::super::strategy::{WriteStaging, copy_single_path};
use super::*;
use crate::state::WriteOperationState;
use crate::testing::{TestOperations, app_path_of};
use crate::transfer::transfer_driver::LeafProgressLedger;

/// Where the archive goes quiet. The copy is stopped at that moment, and nothing comes
/// after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Quiet {
    /// On the way to the second file.
    BetweenFiles,
    /// In a file, once its first chunk is out.
    InAFile,
}

/// A `.tar.gz` of `docs/a.txt` and `docs/b.txt` that goes quiet.
struct QuietArchive {
    inner: Arc<dyn Volume>,
    quiet: Quiet,
    state: Arc<WriteOperationState>,
}

impl Volume for QuietArchive {
    crate::forward_volume_methods!(inner =>
        name, root, list_directory, get_metadata, exists, is_directory, get_space_info, supports_streaming,
        max_concurrent_ops, scan_for_copy, metadata_caps, folder_metadata,
    );

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn extraction_is_sequential(&self, path: &AppPath) -> bool {
        self.inner.extraction_is_sequential(path)
    }

    fn open_read_stream<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let stream = self.inner.open_read_stream(path).await?;
            Ok(QuietStream::over(stream, &self.state))
        })
    }

    fn open_sequential_extract<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn SequentialExtract>, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let extract: Box<dyn SequentialExtract> = Box::new(QuietExtract {
                inner: self.inner.open_sequential_extract(paths).await?,
                quiet: self.quiet,
                state: Arc::clone(&self.state),
                files: 0,
            });
            Ok(extract)
        })
    }
}

struct QuietExtract {
    inner: Box<dyn SequentialExtract>,
    quiet: Quiet,
    state: Arc<WriteOperationState>,
    files: usize,
}

impl SequentialExtract for QuietExtract {
    fn step(&mut self) -> Pin<Box<dyn Future<Output = Result<ExtractStep, VolumeError>> + Send + '_>> {
        Box::pin(async move {
            if self.files == 1 && self.quiet == Quiet::BetweenFiles {
                return stopped_and_quiet(&self.state).await;
            }
            let step = self.inner.step().await?;
            self.files += usize::from(matches!(step, ExtractStep::File(_)));
            Ok(step)
        })
    }

    fn current_stream(&self) -> Box<dyn VolumeReadStream> {
        match self.quiet {
            Quiet::BetweenFiles => self.inner.current_stream(),
            Quiet::InAFile => QuietStream::over(self.inner.current_stream(), &self.state),
        }
    }
}

/// What a stop does to the work, and then nothing.
async fn stopped_and_quiet<T>(state: &WriteOperationState) -> T {
    state.stop_work_after_failure();
    std::future::pending().await
}

struct QuietStream {
    inner: Box<dyn VolumeReadStream>,
    state: Arc<WriteOperationState>,
}

impl QuietStream {
    fn over(inner: Box<dyn VolumeReadStream>, state: &Arc<WriteOperationState>) -> Box<dyn VolumeReadStream> {
        let state = Arc::clone(state);
        Box::new(Self { inner, state })
    }
}

impl VolumeReadStream for QuietStream {
    fn next_chunk(&mut self) -> Pin<Box<dyn Future<Output = Option<Result<Vec<u8>, VolumeError>>> + Send + '_>> {
        Box::pin(async move {
            if self.inner.bytes_read() > 0 {
                return stopped_and_quiet(&self.state).await;
            }
            self.inner.next_chunk().await
        })
    }

    fn total_size(&self) -> StreamLength {
        self.inner.total_size()
    }

    fn bytes_read(&self) -> u64 {
        self.inner.bytes_read()
    }

    fn modified_at(&self) -> Option<std::time::SystemTime> {
        self.inner.modified_at()
    }
}

/// Copies `inner` out of the quiet archive to `/out`: how it ended, and what the
/// destination holds in `/out`'s place.
async fn copy_out(inner: &str, is_directory: bool, quiet: Quiet) -> (Result<(), VolumeError>, Arc<dyn Volume>) {
    let mut builder = ::tar::Builder::new(Vec::new());
    for name in ["docs/a.txt", "docs/b.txt"] {
        let mut header = ::tar::Header::new_ustar();
        header.set_size(5);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, name, &b"alpha"[..]).expect("append");
    }
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&builder.into_inner().expect("tar")).expect("gzip");
    let dir = TestDir::new("quiet-archive");
    let archive = dir.join("set.tar.gz");
    std::fs::write(&archive, gz.finish().expect("gzip")).expect("write");

    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(std::time::Duration::from_millis(50)));
    let source: Arc<dyn Volume> = Arc::new(QuietArchive {
        inner: Arc::new(ArchiveVolume::new_at(
            Arc::new(InMemoryVolume::new("parent").with_local_fs_access()),
            app_path_of(&archive),
            ArchiveFormat::Tar(TarCodec::Gzip),
            VolumeHost::detached(),
        )),
        quiet,
        state: Arc::clone(&state),
    });
    let dest: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("dest"));
    let copied = copy_single_path(
        &source,
        &app_path_of(&archive.join(inner)),
        Some(is_directory),
        SourceFileFacts::default(),
        &dest,
        &app_path_of(Path::new("/out")),
        &state,
        &CreatedPaths::default(),
        &LeafProgressLedger::silent_source(Arc::clone(&state)),
        None,
        WriteStaging::Stage,
    )
    .await;
    (copied.map(|_| ()).map_err(|failure| failure.error), dest)
}

async fn names_in(volume: &Arc<dyn Volume>, folder: &str) -> Vec<String> {
    let listed = volume.list_directory(&app_path_of(Path::new(folder)), None).await;
    listed
        .expect("list")
        .into_iter()
        .map(|entry| entry.name.wire().into_owned())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_reaches_a_pass_thats_quiet_between_files() {
    let (copied, dest) = copy_out("docs", true, Quiet::BetweenFiles).await;
    assert!(matches!(copied, Err(VolumeError::Cancelled(_))), "{copied:?}");
    assert_eq!(
        names_in(&dest, "/out").await,
        ["a.txt"],
        "the finished file stays, alone"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_reaches_a_pass_thats_quiet_in_a_file() {
    let (copied, dest) = copy_out("docs", true, Quiet::InAFile).await;
    assert!(matches!(copied, Err(VolumeError::Cancelled(_))), "{copied:?}");
    assert!(names_in(&dest, "/out").await.is_empty(), "no partial, under any name");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_reaches_a_lone_file_that_goes_quiet() {
    let (copied, dest) = copy_out("docs/a.txt", false, Quiet::InAFile).await;
    assert!(matches!(copied, Err(VolumeError::Cancelled(_))), "{copied:?}");
    assert!(names_in(&dest, "/").await.is_empty(), "no partial, under any name");
}
