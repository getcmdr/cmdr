//! Copying into a folder a sync app keeps in step (OneDrive, Dropbox, iCloud Drive) while the app is
//! busy and every write there times out. Through the real copy pipeline, on a paused clock: minutes
//! of waiting take no time.

use super::*;
use crate::event_sinks::CollectorEventSink;
use crate::testing::TestOperations;
use crate::transfer::silent_server_test_support::SilentServer;
use crate::transfer::volume::{FaultyOp, FaultyVolume};
use crate::types::WriteOperationError;
use cmdr_fs::app_path;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{BackendKind, InMemoryVolume, Volume, VolumeError};
use tokio::time::Instant;

const SECOND: Duration = Duration::from_secs(1);
const MINUTE: Duration = Duration::from_secs(60);
#[cfg(unix)]
const TIMED_OUT: i32 = libc::ETIMEDOUT;
#[cfg(unix)]
const UNREACHABLE: i32 = libc::EHOSTUNREACH;
/// `WSAETIMEDOUT` and `WSAEHOSTUNREACH`.
#[cfg(windows)]
const TIMED_OUT: i32 = 10060;
#[cfg(windows)]
const UNREACHABLE: i32 = 10065;
const BYTES: &[u8] = b"the bytes that have to arrive whole";

/// What the OS says of a file its sync app didn't get to in time.
fn timed_out() -> VolumeError {
    os_error(TIMED_OUT)
}

fn os_error(errno: i32) -> VolumeError {
    VolumeError::IoError {
        message: "the OS said no".into(),
        raw_os_error: Some(errno),
    }
}

fn disk(name: &str) -> InMemoryVolume {
    InMemoryVolume::new(name).with_space_info(1_000_000_000, 1_000_000_000)
}

fn synced() -> InMemoryVolume {
    disk("Macintosh HD").in_a_folder_of("OneDrive")
}

type Dest = Arc<FaultyVolume<InMemoryVolume>>;

/// `inner`, whose first `calls` calls to `op` fail with `error`.
fn busy(inner: InMemoryVolume, op: FaultyOp, calls: usize, error: VolumeError) -> Dest {
    FaultyVolume::wrapping(Arc::new(inner))
        .failing_call(op, 1, error)
        .for_calls(calls)
        .arc()
}

/// `/album/a.txt` on its way from a NAS to `dest`.
struct Copying {
    engine: TestOperations,
    state: Arc<WriteOperationState>,
    dest: Dest,
}

impl Copying {
    fn to(dest: Dest) -> Self {
        let host = VolumeHost::builder().runtime(tokio::runtime::Handle::current()).build();
        let engine = TestOperations::with(|builder| builder.volume_host(host));
        let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
        Self { engine, state, dest }
    }

    async fn run(&self) -> Result<(), WriteOperationError> {
        let nas = SilentServer::new(BackendKind::Webdav, "nas", InMemoryVolume::new("Testnas"));
        nas.inner.create_directory(app_path!("/album")).await.expect("a folder");
        let file = app_path!("/album/a.txt");
        nas.inner.create_file(file, BYTES).await.expect("a file");
        let op = self.engine.register_state("synced-folder", Arc::clone(&self.state));
        copy_volumes_with_progress(
            Arc::new(CollectorEventSink::new()),
            op.id(),
            &self.state,
            nas,
            &[app_path!("/album").to_owned()],
            Arc::clone(&self.dest) as Arc<dyn Volume>,
            app_path!("/"),
            &VolumeCopyConfig::default(),
        )
        .await
        .map_err(|failure| failure.error)
    }

    /// Lets the copy start to wait, and says for whom.
    async fn waits(&self) -> String {
        loop {
            if let Some(name) = self.state.outage.waiting_for() {
                return name;
            }
            pass(Duration::from_millis(10)).await;
        }
    }

    async fn landed(&self) -> Option<Vec<u8>> {
        let mut stream = self
            .dest
            .inner()
            .open_read_stream(app_path!("/album/a.txt"))
            .await
            .ok()?;
        stream.next_chunk().await?.ok()
    }

    /// Everything in the new folder.
    async fn names(&self) -> Vec<String> {
        let rows = self.dest.inner().list_directory(app_path!("/album"), None).await;
        let rows = rows.unwrap_or_default();
        rows.into_iter().map(|row| row.name.wire().into_owned()).collect()
    }
}

/// Lets `time` go by on the cell's paused clock.
async fn pass(time: Duration) {
    // allowed-test-sleep: virtual time on a `start_paused` runtime, so nothing really waits.
    tokio::time::sleep(time).await;
}

/// Busy for two minutes, at any step: the look at the destination folder, the new folder's create,
/// the write, or the landing's rename. The copy waits, says for which app, and lands the file whole.
#[tokio::test(start_paused = true)]
async fn a_sync_app_that_is_busy_for_minutes_is_waited_for() {
    let steps = [
        (FaultyOp::CreateDirectory, None),
        (FaultyOp::CreateDirectory, Some("/album")),
        (FaultyOp::WriteFromStream, None),
        (FaultyOp::Rename, None),
    ];
    for (op, at) in steps {
        let dest = FaultyVolume::wrapping(Arc::new(synced())).for_calls(8);
        let copying = Copying::to(match at {
            Some(at) => dest.failing_call_at(op, at, 1, timed_out()).arc(),
            None => dest.failing_call(op, 1, timed_out()).arc(),
        });
        let began = Instant::now();

        let (ended, waited_for) = tokio::join!(copying.run(), async {
            tokio::time::timeout(MINUTE, copying.waits()).await
        });

        assert!(copying.dest.fault_fired(op));
        assert!(ended.is_ok(), "{op:?}: {ended:?}");
        assert_eq!(waited_for.as_deref(), Ok("OneDrive"), "{op:?}");
        assert!(began.elapsed() > MINUTE, "{op:?}: {:?}", began.elapsed());
        assert_eq!(copying.names().await, ["a.txt"], "{op:?}");
        assert_eq!(copying.landed().await.as_deref(), Some(BYTES), "{op:?}");
        assert_eq!(
            copying.state.outage.waiting_for(),
            None,
            "{op:?}: nothing waits any more"
        );
    }
}

/// One that never gets to it ends the copy on the disk's own words, ❌ never on the server the
/// files come from, which answered all along.
#[tokio::test(start_paused = true)]
async fn a_sync_app_that_never_gets_to_it_ends_the_copy() {
    let copying = Copying::to(busy(synced(), FaultyOp::WriteFromStream, usize::MAX, timed_out()));
    let began = Instant::now();

    let ended = copying.run().await;

    assert!(matches!(ended, Err(WriteOperationError::IoError { .. })), "{ended:?}");
    assert!(
        (5 * MINUTE..20 * MINUTE).contains(&began.elapsed()),
        "{:?}",
        began.elapsed()
    );
    assert_eq!(copying.names().await, [""; 0], "nothing of ours is left");
}

#[tokio::test(start_paused = true)]
async fn a_cancel_ends_the_wait_for_a_sync_app_at_once() {
    let copying = Copying::to(busy(synced(), FaultyOp::WriteFromStream, usize::MAX, timed_out()));

    let (ended, cancelled_at) = tokio::join!(copying.run(), async {
        copying.waits().await;
        // Into one of the long waits.
        pass(40 * SECOND).await;
        let op = OperationId::from_wire("synced-folder");
        copying.engine.cancel_write_operation(&op, false);
        Instant::now()
    });

    assert!(matches!(ended, Err(WriteOperationError::Cancelled { .. })), "{ended:?}");
    assert!(cancelled_at.elapsed() < SECOND, "{:?}", cancelled_at.elapsed());
}

/// A pause asks the folder nothing, and a resume asks it at once.
#[tokio::test(start_paused = true)]
async fn a_pause_parks_the_wait_for_a_sync_app() {
    let copying = Copying::to(busy(synced(), FaultyOp::WriteFromStream, 6, timed_out()));
    let writes = || copying.dest.calls_to(FaultyOp::WriteFromStream);

    let (ended, ()) = tokio::join!(copying.run(), async {
        while writes() < 6 {
            pass(SECOND).await;
        }
        copying.state.pause_gate.pause();
        pass(60 * MINUTE).await;
        assert_eq!(writes(), 6, "a paused copy asks nothing");
        copying.state.pause_gate.resume();
        pass(SECOND).await;
        assert_eq!(writes(), 7, "a resume ends the wait");
    });

    assert!(ended.is_ok(), "{ended:?}");
    assert_eq!(copying.landed().await.as_deref(), Some(BYTES));
}

/// Any other local folder, and any other fault in a synced one, keeps the two quick tries.
#[tokio::test(start_paused = true)]
async fn nothing_else_on_this_computer_is_waited_for() {
    let unreachable = os_error(UNREACHABLE);
    for (dest, error) in [(disk("Macintosh HD"), timed_out()), (synced(), unreachable)] {
        let copying = Copying::to(busy(dest, FaultyOp::WriteFromStream, usize::MAX, error));
        let began = Instant::now();

        let ended = copying.run().await;

        assert!(ended.is_err());
        assert_eq!(copying.dest.calls_to(FaultyOp::WriteFromStream), 3);
        assert!(began.elapsed() < 5 * SECOND, "{:?}", began.elapsed());
        assert_eq!(copying.state.outage.waiting_for(), None);
    }
}
