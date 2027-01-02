//! A WebDAV download whose body is cut in the middle: by a server that lost patience while the
//! person had the transfer paused, or by a connection that broke. It's fetched again, carried on
//! from the last byte the disk has, and a pause costs nothing of the file's patience.
//!
//! No Docker: a few dozen lines of HTTP in the test's own process cut each body where a cell says.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, test_volume_id, wait_until_async};
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::host::credentials::InMemoryCredentials;
use cmdr_fs::volume::{ConnectionState, Volume};
use cmdr_operation_log::types::Initiator;
use cmdr_operations::testing::{
    CollectorEventSink, OutagePolicy, TestOperations, copy_volumes_with_progress, new_operation_state, under_root,
};
use cmdr_operations::{
    SourceFingerprint, SyncRun, SyncSide, SyncStep, TargetExpectation, VolumeCopyConfig, WriteOperationError,
};
use cmdr_webdav::volume::testing::{FIXTURE_USER, fixture_target};
use cmdr_webdav::{WebdavConnectionParams, WebdavVolume, connect_webdav_volume};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use super::network_semantics_test_support::{local_volume, names_in, try_read};
use super::network_transfer_test_support::{place_on, self_describing_bytes};

/// Just inside the 8 s nextest gives a test.
const WAIT: Duration = Duration::from_secs(7);
const FILE_BYTES: usize = 1024 * 1024;
/// How much of a body arrives before its cut.
const SENT: usize = 300 * 1024;

/// Ask again at once: what's under test is that it does, not the production cadence.
const CADENCE: &[Duration] = &[Duration::from_millis(1)];

/// What a GET's body does.
#[derive(Clone, Copy)]
enum Bodies {
    /// The first this many end after [`SENT`] bytes, once the cell lets each go.
    CutFirst(usize),
    /// None ever gets past byte [`SENT`] of the file, whatever it asked for.
    NeverPast,
}

struct Shared {
    files: usize,
    bodies: Bodies,
    /// Where each GET started, in order.
    gets: std::sync::Mutex<Vec<usize>>,
    /// Bodies sent up to their cut, which wait for a permit here to be cut.
    holding: AtomicUsize,
    cuts: Semaphore,
}

/// A server with `f0.bin`, `f1.bin`, and so on in its one folder.
struct CuttingDav {
    port: u16,
    shared: Arc<Shared>,
}

fn content(n: usize) -> Vec<u8> {
    self_describing_bytes(FILE_BYTES, &format!("cut-{n}"))
}

impl CuttingDav {
    async fn start(files: usize, bodies: Bodies) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("a port");
        let port = listener.local_addr().expect("its address").port();
        let shared = Arc::new(Shared {
            files,
            bodies,
            gets: Default::default(),
            holding: AtomicUsize::new(0),
            cuts: Semaphore::new(0),
        });
        let serving = Arc::clone(&shared);
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                tokio::spawn(answer(socket, Arc::clone(&serving)));
            }
        });
        Self { port, shared }
    }

    async fn connect(&self) -> Arc<WebdavVolume> {
        let mut base_url = fixture_target("APACHE", 13480, FIXTURE_USER).base_url;
        base_url.set_port(Some(self.port)).expect("an http URL takes a port");
        let params = WebdavConnectionParams::new(base_url, FIXTURE_USER, "/");
        let secrets = InMemoryCredentials::new().with_entry(
            &params.credential_service(),
            Some(FIXTURE_USER),
            FIXTURE_USER,
            "secret",
        );
        let host = VolumeHost::builder().credentials(Arc::new(secrets)).build();
        let id = test_volume_id(&format!("webdav-cutting-{}", self.port));
        let volume = connect_webdav_volume("Testnas", &id, params, host, CancellationToken::new());
        Arc::new(volume.await.expect("the server answers the connect probe"))
    }

    fn gets(&self) -> Vec<usize> {
        self.shared.gets.lock_ignore_poison().clone()
    }

    /// Waits until `bodies` are stopped at their cut.
    async fn holds(&self, bodies: usize) {
        wait_until_async(WAIT, "the bodies to reach their cut", || {
            self.shared.holding.load(Ordering::SeqCst) >= bodies
        })
        .await;
    }

    fn cut(&self, bodies: usize) {
        self.shared.cuts.add_permits(bodies);
    }
}

async fn answer(mut socket: TcpStream, shared: Arc<Shared>) -> Option<()> {
    let mut head = Vec::new();
    while !head.windows(4).any(|end| end == b"\r\n\r\n") {
        let mut some = [0_u8; 4096];
        let read = socket.read(&mut some).await.ok().filter(|read| *read > 0)?;
        head.extend_from_slice(&some[..read]);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let mut first = head.lines().next()?.split_whitespace();
    let (method, path) = (first.next()?, first.next()?);
    let header = |name: &str| {
        head.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name).then(|| value.trim().to_string())
        })
    };
    let rel = path.strip_prefix("/dav/")?;
    let file = (0..shared.files).find(|n| rel == format!("f{n}.bin"));
    match (method, file) {
        ("PROPFIND", _) if rel.is_empty() || file.is_some() => {
            let rows = match file {
                Some(n) => row(n),
                None if header("depth").as_deref() == Some("1") => {
                    folder() + &(0..shared.files).map(row).collect::<String>()
                }
                None => folder(),
            };
            let body = format!("<?xml version=\"1.0\"?><D:multistatus xmlns:D=\"DAV:\">{rows}</D:multistatus>");
            respond(&mut socket, "207 Multi-Status", &body).await
        }
        ("OPTIONS", _) => respond(&mut socket, "200 OK", "").await,
        ("GET", Some(n)) => {
            let from = header("range").and_then(|range| range.strip_prefix("bytes=")?.split_once('-')?.0.parse().ok());
            get(&mut socket, &shared, n, from).await
        }
        _ => respond(&mut socket, "404 Not Found", "").await,
    }
}

fn folder() -> String {
    "<D:response><D:href>/dav/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop>\
     <D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>"
        .to_string()
}

fn row(n: usize) -> String {
    format!(
        "<D:response><D:href>/dav/f{n}.bin</D:href><D:propstat><D:prop><D:resourcetype/>\
         <D:getcontentlength>{FILE_BYTES}</D:getcontentlength></D:prop><D:status>HTTP/1.1 200 OK</D:status>\
         </D:propstat></D:response>"
    )
}

async fn respond(socket: &mut TcpStream, status: &str, body: &str) -> Option<()> {
    let length = body.len();
    let answer = format!("HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}");
    socket.write_all(answer.as_bytes()).await.ok()?;
    socket.shutdown().await.ok()
}

/// A whole GET names its length up front. A ranged one names the file's alone (`Content-Range`), as
/// a proxy that strips `Content-Length` leaves it, so both ways a short body shows are met.
async fn get(socket: &mut TcpStream, shared: &Shared, n: usize, range: Option<usize>) -> Option<()> {
    let from = range.unwrap_or(0);
    let nth = {
        let mut gets = shared.gets.lock_ignore_poison();
        gets.push(from);
        gets.len()
    };
    let head = match range {
        Some(from) => format!(
            "206 Partial Content\r\nContent-Range: bytes {from}-{}/{FILE_BYTES}",
            FILE_BYTES - 1
        ),
        None => format!("200 OK\r\nContent-Length: {FILE_BYTES}"),
    };
    let head = format!("HTTP/1.1 {head}\r\nETag: \"v{n}\"\r\nConnection: close\r\n\r\n");
    socket.write_all(head.as_bytes()).await.ok()?;
    let until = match shared.bodies {
        Bodies::CutFirst(cut) if nth <= cut => (from + SENT).min(FILE_BYTES),
        Bodies::CutFirst(_) => FILE_BYTES,
        Bodies::NeverPast => SENT.max(from),
    };
    socket.write_all(&content(n)[from..until]).await.ok()?;
    if matches!(shared.bodies, Bodies::CutFirst(_)) && until < FILE_BYTES {
        shared.holding.fetch_add(1, Ordering::SeqCst);
        shared.cuts.acquire().await.ok()?.forget();
    }
    socket.shutdown().await.ok()
}

/// One copy of `f0.bin` to a local folder, with `patience` for a server that lets it down.
struct Download {
    engine: TestOperations,
    remote: Arc<WebdavVolume>,
    local: Arc<dyn Volume>,
    _dir: TestDir,
}

impl Download {
    async fn from(server: &CuttingDav) -> Self {
        let (dir, local) = local_volume("webdav-cut-download");
        Self {
            engine: TestOperations::new(),
            remote: server.connect().await,
            local,
            _dir: dir,
        }
    }

    /// Runs the copy, `meanwhile` beside it with the operation's pause.
    async fn run<M: Future<Output = ()>>(
        &self,
        patience: Duration,
        meanwhile: impl FnOnce(Arc<cmdr_operations::testing::WriteOperationState>) -> M,
    ) -> Result<(), WriteOperationError> {
        let state = new_operation_state(&self.engine, Duration::from_millis(50)).with_outage_policy(OutagePolicy {
            budget: patience,
            cadence: CADENCE,
            poll_every: Duration::from_millis(5),
            attempt_timeout: Duration::from_secs(5),
        });
        let state = Arc::new(state);
        let op = self.engine.register_state("webdav-cut-download", Arc::clone(&state));
        let source = Arc::clone(&self.remote) as Arc<dyn Volume>;
        let sources = [place_on(&*source, Path::new("f0.bin"))];
        let config = VolumeCopyConfig::default();
        let into = place_on(&*self.local, Path::new(""));
        let copy = copy_volumes_with_progress(
            Arc::new(CollectorEventSink::new()),
            op.id(),
            &state,
            source,
            &sources,
            Arc::clone(&self.local),
            &into,
            &config,
        );
        let (ended, ()) = tokio::join!(copy, meanwhile(Arc::clone(&state)));
        ended.map_err(|failure| failure.error)
    }

    async fn assert_landed(&self) {
        assert_eq!(names_in(&*self.local, Path::new("")).await, ["f0.bin"]);
        let landed = try_read(&*self.local, Path::new("f0.bin")).await;
        assert!(landed == Some(content(0)), "the file must land byte for byte");
    }
}

/// A connection cut mid-body costs the file one more request, for the rest of it. The server is
/// fine, so its volume never reads as disconnected.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_whose_body_is_cut_carries_on_from_there() {
    let server = CuttingDav::start(1, Bodies::CutFirst(1)).await;
    server.cut(1);
    let download = Download::from(&server).await;

    let ended = download.run(Duration::from_secs(30), |_| async {}).await;

    assert!(ended.is_ok(), "{ended:?}");
    download.assert_landed().await;
    assert_eq!(server.gets(), [0, SENT], "only the rest is fetched again");
    assert_eq!(download.remote.connection_state(), Some(ConnectionState::Direct));
}

/// Cut during a pause, several times over, with no patience at all to spend: each is the pause's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_body_cut_during_a_pause_costs_no_patience() {
    let server = CuttingDav::start(1, Bodies::CutFirst(3)).await;
    let download = Download::from(&server).await;

    let ended = download
        .run(Duration::ZERO, |state| async move {
            for pause in 1..=3 {
                server.holds(pause).await;
                state.pause_gate.pause();
                server.cut(1);
                state.pause_gate.resume();
            }
            wait_until_async(WAIT, "the last request", || server.gets().len() == 4).await;
            assert_eq!(server.gets(), [0, SENT, 2 * SENT, 3 * SENT]);
        })
        .await;

    assert!(ended.is_ok(), "{ended:?}");
    download.assert_landed().await;
}

/// A body that always ends short, from a server that answers everything else, ends as a failure
/// once the file's tries are used up, and nothing short ever lands.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_body_that_always_ends_short_fails_in_the_end_and_lands_nothing() {
    let server = CuttingDav::start(1, Bodies::NeverPast).await;
    let download = Download::from(&server).await;

    let ended = download.run(Duration::from_secs(30), |_| async {}).await;

    assert!(
        matches!(ended, Err(WriteOperationError::ServerConnectionLost { .. })),
        "{ended:?}"
    );
    assert_eq!(names_in(&*download.local, Path::new("")).await, [""; 0]);
    // The first, and twenty that gained nothing (`MAX_FRUITLESS_RUNS`).
    let gets = server.gets();
    assert_eq!(gets.len(), 21, "{gets:?}");
}

/// A synchronize with four downloads in flight, paused until the server has dropped all four.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_synchronize_paused_past_the_servers_patience_finishes() {
    a_synchronize_survives_four_cuts(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_synchronize_whose_bodies_are_cut_finishes() {
    a_synchronize_survives_four_cuts(false).await;
}

async fn a_synchronize_survives_four_cuts(paused: bool) {
    const FILES: usize = 4;
    let server = CuttingDav::start(FILES, Bodies::CutFirst(FILES)).await;
    let remote = server.connect().await as Arc<dyn Volume>;
    let (_dir, local) = local_volume("webdav-cut-synchronize");
    let engine = TestOperations::new();
    let (left, right) = (test_volume_id("cut-left"), test_volume_id("cut-right"));
    engine.volumes().register(&left, Arc::clone(&remote));
    engine.volumes().register(&right, Arc::clone(&local));
    let mut steps = Vec::new();
    for n in 0..FILES {
        let rel_path = format!("f{n}.bin");
        let source = under_root(&*remote, &rel_path);
        steps.push(SyncStep::Copy {
            from: SyncSide::Left,
            rel_path,
            landing_rel_path: None,
            overwrite: false,
            source: SourceFingerprint::read_on(&*remote, &source).await.expect("the file"),
            target: TargetExpectation::Absent,
            size_hint: None,
            replacement: None,
        });
    }
    let events = Arc::new(CollectorEventSink::new());
    let run = SyncRun {
        left_volume_id: left,
        left_root: place_on(&*remote, Path::new("")),
        right_volume_id: right,
        right_root: place_on(&*local, Path::new("")),
        steps,
        progress_interval_ms: 0,
        space_shortfall: Default::default(),
        accept_hidden_links: false,
    };
    let started = engine.start_sync(Arc::clone(&events) as _, run, Initiator::User).await;
    let id = started.expect("the run starts").operation_id;

    server.holds(FILES).await;
    if paused {
        engine.pause_operation(&id);
    }
    server.cut(FILES);
    if paused {
        engine.resume_operation(&id);
    }
    wait_until_async(WAIT, "the run to settle", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;

    let errors = events.errors.lock_ignore_poison().clone();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(events.complete.lock_ignore_poison().len(), 1);
    for n in 0..FILES {
        let landed = try_read(&*local, &PathBuf::from(format!("f{n}.bin"))).await;
        assert!(landed == Some(content(n)), "f{n}.bin must land byte for byte");
    }
    assert_eq!(server.gets().len(), 2 * FILES, "each file is fetched twice, no more");
}
