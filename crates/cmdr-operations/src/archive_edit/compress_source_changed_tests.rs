//! A file that changes while a compress reads it. One that grew (a live log) goes
//! in as it was when the compress began, without a word. Any other change stops
//! the compress: the failure names that file, ❌ never the destination, and no
//! half-written archive stays behind.

use std::future::Future;
use std::pin::Pin;

use cmdr_archive::{ArchiveByteSource, ArchiveFormat, ArchiveIndex, BytesSource};
use cmdr_fs::app_path;
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::{FileEntry, ListedNode};
use cmdr_fs::rt::Runtime;
use cmdr_fs::volume::{InMemoryVolume, ListingProgress, VolumeError, VolumeReadStream};
use tokio_util::sync::CancellationToken;

use super::test_support::*;
use crate::testing::app_path_of;

const PLANNED: &[u8] = b"the bytes the plan saw";

#[derive(Debug, Clone, Copy)]
enum From {
    Local,
    Server,
}

/// The source of one run: `logs/day/live.log`, on a local disk or a server.
struct Source {
    volume: Arc<dyn Volume>,
    logs: PathBuf,
    live: AppPathBuf,
    kind: Kind,
}

enum Kind {
    Local(tempfile::TempDir),
    Server(Arc<InMemoryVolume>),
}

impl Source {
    async fn new(from: From) -> Self {
        match from {
            From::Local => {
                let dir = tempfile::tempdir().expect("tempdir");
                let day = dir.path().join("logs/day");
                std::fs::create_dir_all(&day).expect("mkdir");
                std::fs::write(day.join("live.log"), PLANNED).expect("write");
                Self {
                    volume: Arc::new(cmdr_local::LocalVolume::local_folder(
                        "src",
                        dir.path().to_path_buf(),
                        crate::host::testing::pane_order_host(),
                    )),
                    logs: dir.path().join("logs"),
                    live: app_path_of(&day.join("live.log")),
                    kind: Kind::Local(dir),
                }
            }
            From::Server => {
                let server = Arc::new(InMemoryVolume::new("Server").with_lane_key(unique_lane_id()));
                for dir in [app_path!("/logs"), app_path!("/logs/day")] {
                    server.create_directory(dir).await.expect("mkdir");
                }
                let live = app_path!("/logs/day/live.log").to_owned();
                server.create_file(&live, PLANNED).await.expect("write");
                Self {
                    volume: Arc::clone(&server) as Arc<dyn Volume>,
                    logs: PathBuf::from("/logs"),
                    live,
                    kind: Kind::Server(server),
                }
            }
        }
    }

    /// Puts `bytes` in the file, which stays the same file.
    async fn rewrite(&self, bytes: &[u8]) {
        match &self.kind {
            Kind::Local(dir) => std::fs::write(dir.path().join("logs/day/live.log"), bytes).expect("rewrite"),
            Kind::Server(server) => server.replace_file_from_outside(&self.live, bytes.to_vec(), 1_700_000_000),
        }
    }

    /// Puts another file holding `bytes` in its place, as an app that saves safely does.
    async fn replace(&self, bytes: &[u8]) {
        match &self.kind {
            Kind::Local(dir) => {
                let day = dir.path().join("logs/day");
                std::fs::write(dir.path().join("new.log"), bytes).expect("write the new file");
                std::fs::rename(dir.path().join("new.log"), day.join("live.log")).expect("replace");
            }
            Kind::Server(server) => {
                server.delete(&self.live).await.expect("remove the old version");
                server.create_file(&self.live, bytes).await.expect("create the new one");
            }
        }
    }

    async fn remove(&self) {
        match &self.kind {
            Kind::Local(dir) => std::fs::remove_file(dir.path().join("logs/day/live.log")).expect("remove"),
            Kind::Server(server) => server.delete(&self.live).await.expect("remove"),
        }
    }
}

/// What happens to the file between the plan and the read.
#[derive(Debug, Clone, Copy)]
enum Change {
    Grows,
    Shrinks,
    Vanishes,
    /// Another file takes its place, a bigger one, so its size alone reads as growth.
    Replaced,
}

/// Compresses the `logs` folder over an existing archive while `change` happens
/// to the file inside it, and returns what it reported and the folder it wrote into.
async fn compress_while(
    change: Change,
    source: &Source,
    archive_name: &str,
) -> (Arc<PhaseGateSink>, tempfile::TempDir) {
    let engine = TestOperations::new();
    let dest_dir = tempfile::tempdir().expect("tempdir");
    let archive = dest_dir.path().join(archive_name);
    std::fs::write(&archive, b"the old archive").expect("seed the old archive");

    // The first `Compressing` tick comes after the plan and before any read.
    let events = PhaseGateSink::new(WriteOperationPhase::Compressing);
    engine
        .compress_start(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            Arc::clone(&source.volume),
            vec![source.logs.clone()],
            archive.clone(),
            unique_lane_id(),
            ConflictResolution::Overwrite,
            0,
            None,
            None,
            cmdr_operation_log::types::Initiator::User,
        )
        .await
        .expect("start compress");
    wait_until_async(Duration::from_secs(5), "the plan", || events.entered()).await;
    let more = [PLANNED, b", and more"].concat();
    match change {
        Change::Grows => source.rewrite(&more).await,
        Change::Shrinks => source.rewrite(b"rotated").await,
        Change::Vanishes => source.remove().await,
        Change::Replaced => source.replace(&more).await,
    }
    events.release();
    wait_until_async(Duration::from_secs(5), "the compress to settle", || {
        !events.inner.settled.lock_ignore_poison().is_empty()
    })
    .await;
    (events, dest_dir)
}

/// [`compress_while`] for a change that stops it: the error, having checked that only the old
/// archive is left.
async fn stopped_while(change: Change, source: &Source, archive_name: &str) -> WriteOperationError {
    let (events, dest_dir) = compress_while(change, source, archive_name).await;
    assert!(events.inner.complete.lock_ignore_poison().is_empty());
    let left: Vec<_> = std::fs::read_dir(dest_dir.path())
        .expect("list")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert_eq!(left, [archive_name], "the half-written archive is gone");
    assert_eq!(
        std::fs::read(dest_dir.path().join(archive_name)).expect("read"),
        b"the old archive"
    );
    events.inner.errors.lock_ignore_poison()[0].error.clone()
}

const FORMATS: [&str; 2] = ["logs.zip", "logs.7z"];

/// The bytes of `inner` in the archive at `path`, read the way the app opens a file in it.
async fn packed_bytes(path: &Path, inner: &str) -> Vec<u8> {
    let format = match path.extension().is_some_and(|extension| extension == "7z") {
        true => ArchiveFormat::SevenZ,
        false => ArchiveFormat::Zip,
    };
    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(std::fs::read(path).expect("read it")));
    let index = ArchiveIndex::parse(Arc::clone(&source), format, None).expect("parse");
    let mut reader = index
        .open_read(inner, source, None, &Runtime::current())
        .expect("open the entry");
    let mut bytes = Vec::new();
    while let Some(chunk) = reader.next_chunk().await {
        bytes.extend(chunk.expect("a chunk"));
    }
    bytes
}

/// Pinned by #2330: a live log never stops growing, so stopping for one would leave its
/// folder impossible to compress.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_grows_is_packed_as_it_was_without_a_word() {
    for from in [From::Local, From::Server] {
        for archive in FORMATS {
            let source = Source::new(from).await;
            let (events, dest_dir) = compress_while(Change::Grows, &source, archive).await;
            let errors = events.inner.errors.lock_ignore_poison().clone();
            assert!(errors.is_empty(), "{from:?}, {archive}: {errors:?}");
            let packed = packed_bytes(&dest_dir.path().join(archive), "logs/day/live.log").await;
            assert_eq!(packed, PLANNED, "{from:?}, {archive}");
            let complete = events.inner.complete.lock_ignore_poison();
            assert_eq!(complete[0].bytes_processed, PLANNED.len() as u64, "{from:?}, {archive}");
            assert!(complete[0].left_out.is_none() && complete[0].skip_reasons.is_empty());
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_shrinks_is_named_as_the_one_that_changed() {
    for from in [From::Local, From::Server] {
        for archive in FORMATS {
            let source = Source::new(from).await;
            let error = stopped_while(Change::Shrinks, &source, archive).await;
            assert!(
                matches!(&error, WriteOperationError::SourceChanged { path } if *path == source.live.wire()),
                "{from:?}, {archive}: {error:?}"
            );
        }
    }
}

/// The first bytes of another file are no version of either, so a bigger one in its place isn't
/// growth. A local disk says which file it is, and so do an NFS and an SMB listing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_another_one_replaced_is_named_as_the_one_that_changed() {
    for from in [From::Local, From::Server] {
        for archive in FORMATS {
            let mut source = Source::new(from).await;
            if let Kind::Server(server) = &source.kind {
                source.volume = Arc::new(NamesNodes {
                    inner: Arc::clone(server),
                    says_it_changed: false,
                });
            }
            let error = stopped_while(Change::Replaced, &source, archive).await;
            assert!(
                matches!(&error, WriteOperationError::SourceChanged { path } if *path == source.live.wire()),
                "{from:?}, {archive}: {error:?}"
            );
        }
    }
}

/// A server can say itself that the file isn't the version it was asked for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_its_server_says_changed_is_named_as_the_one_that_changed() {
    for archive in FORMATS {
        let mut source = Source::new(From::Server).await;
        if let Kind::Server(server) = &source.kind {
            source.volume = Arc::new(NamesNodes {
                inner: Arc::clone(server),
                says_it_changed: true,
            });
        }
        let error = stopped_while(Change::Grows, &source, archive).await;
        assert!(
            matches!(&error, WriteOperationError::SourceChanged { path } if *path == source.live.wire()),
            "{archive}: {error:?}"
        );
    }
}

/// A server whose listings say which node each row is.
struct NamesNodes {
    inner: Arc<InMemoryVolume>,
    /// Whether it refuses every read, because the file changed.
    says_it_changed: bool,
}

impl NamesNodes {
    async fn named(&self, mut entry: FileEntry) -> FileEntry {
        let path = entry.path.clone();
        let node = self.inner.node_identity(&path).await.expect("a node").expect("a node");
        entry.node_id = Some(ListedNode::InFolder(node.inode));
        entry
    }
}

crate::forward_volume_methods!(impl Volume for NamesNodes, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let mut rows = Vec::new();
            for row in self.inner.list_directory(path, on_progress).await? {
                rows.push(self.named(row).await);
            }
            Ok(rows)
        })
    }
    fn list_directory_with_cancel<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
        _cancel: Option<&'a CancellationToken>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        self.list_directory(path, on_progress)
    }
    fn open_read_stream<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        match self.says_it_changed {
            true => Box::pin(async move { Err(VolumeError::SourceChanged(path.wire().into_owned())) }),
            false => self.inner.open_read_stream(path),
        }
    }
});

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_cant_be_read_is_named_by_its_whole_path() {
    for from in [From::Local, From::Server] {
        for archive in FORMATS {
            let source = Source::new(from).await;
            let error = stopped_while(Change::Vanishes, &source, archive).await;
            assert!(
                matches!(&error, WriteOperationError::ReadError { path, .. } if *path == source.live.wire()),
                "{from:?}, {archive}: {error:?}"
            );
        }
    }
}
