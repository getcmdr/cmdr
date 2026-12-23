//! A file that changes size while a compress reads it: the failure names that
//! file, ❌ never the destination, and no half-written archive stays behind.

use cmdr_fs::app_path;
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::volume::InMemoryVolume;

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

    async fn rewrite(&self, bytes: &[u8]) {
        match &self.kind {
            Kind::Local(dir) => std::fs::write(dir.path().join("logs/day/live.log"), bytes).expect("rewrite"),
            Kind::Server(server) => {
                server.delete(&self.live).await.expect("remove the old version");
                server.create_file(&self.live, bytes).await.expect("rewrite");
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
}

/// Compresses the `logs` folder over an existing archive while `change` happens
/// to the file inside it, and returns the error, having checked that only the
/// old archive is left.
async fn compress_while(change: Change, from: From, archive_name: &str) -> (WriteOperationError, Source) {
    let engine = TestOperations::new();
    let source = Source::new(from).await;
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
    match change {
        Change::Grows => source.rewrite(&[PLANNED, b", and more"].concat()).await,
        Change::Shrinks => source.rewrite(b"rotated").await,
        Change::Vanishes => source.remove().await,
    }
    events.release();
    wait_until_async(Duration::from_secs(5), "the compress to settle", || {
        !events.inner.settled.lock_ignore_poison().is_empty()
    })
    .await;

    assert!(events.inner.complete.lock_ignore_poison().is_empty());
    let left: Vec<_> = std::fs::read_dir(dest_dir.path())
        .expect("list")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert_eq!(left, [archive_name], "the half-written archive is gone");
    assert_eq!(std::fs::read(&archive).expect("read"), b"the old archive");
    let error = events.inner.errors.lock_ignore_poison()[0].error.clone();
    (error, source)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_grows_or_shrinks_is_named_as_the_one_that_changed() {
    for change in [Change::Grows, Change::Shrinks] {
        for from in [From::Local, From::Server] {
            for archive in ["logs.zip", "logs.7z"] {
                let (error, source) = compress_while(change, from, archive).await;
                assert!(
                    matches!(&error, WriteOperationError::SourceChanged { path } if *path == source.live.wire()),
                    "{change:?}, {from:?}, {archive}: {error:?}"
                );
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_cant_be_read_is_named_by_its_whole_path() {
    for from in [From::Local, From::Server] {
        for archive in ["logs.zip", "logs.7z"] {
            let (error, source) = compress_while(Change::Vanishes, from, archive).await;
            assert!(
                matches!(&error, WriteOperationError::ReadError { path, .. } if *path == source.live.wire()),
                "{from:?}, {archive}: {error:?}"
            );
        }
    }
}
