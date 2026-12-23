//! [`FakeDav`]: a few dozen lines of HTTP/1.1 in the test's process, for cells
//! that need a server to misbehave in a way the Docker fixtures can't. No
//! Docker, so its cells run in the plain crate lane.
//!
//! It answers one request per connection (`Connection: close`) and serves one
//! collection, `/dav/`, with these files:
//!
//! - `slow.txt`: ten bytes, one every 300 ms, answered `200` (the `Range`
//!   ignored, which the backend handles). The slow body `slow_server_test.rs`
//!   is about.
//! - `nolength.txt`: ten bytes with no `Content-Length`, the way a proxy that
//!   strips it answers; a ranged GET answers `206` naming the full length in
//!   `Content-Range`.
//! - `cut.txt`: as `nolength.txt`, cut off after three bytes.
//!
//! [`Mode`] switches what it does right now: hold listings, ignore the silence
//! watch's probes, or go silent altogether.
//!
//! Under `/dav/tree/` it is a small writable server instead ([`Tree`]):
//! PROPFIND, MKCOL, PUT, DELETE (recursive, as the protocol's is), and MOVE
//! with `Overwrite`. A cell scripts ANOTHER client into it with
//! [`FakeDav::after`]: something that lands the moment a given request has been
//! answered, which is the race a Docker server can't be timed into. What it does
//! with an upload that names no length is a policy ([`FakeDav::lengthless_puts`],
//! `fake_uploads.rs`). ❗ It ignores `If-None-Match` on a PUT, as nginx's DAV
//! module and rclone do, so nothing but the volume's own care keeps a taken name;
//! [`FakeDav::ignore_overwrite`] takes `Overwrite: F` away as well.
//!
//! Under `/remote.php/dav/` the same tree is a small Nextcloud, for
//! [`FakeDav::connected_as_nextcloud`]: it names the account in `X-User-Id`, its
//! rows carry `nc:creation_time`, it honors `If-None-Match`, and a MOVE of an
//! uploads collection's `.file` assembles its chunks.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::host::credentials::{CredentialStore, InMemoryCredentials};
use cmdr_fs::volume::host::events::{RecordingVolumeEvents, VolumeEventSink};
use cmdr_fs::volume::liveness::Timings;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedRwLockReadGuard, watch};
use tokio_util::sync::CancellationToken;
use url::Url;

use super::fake_tree::{Landing, NEXTCLOUD_FILES, Node, TREE, Tree, in_the_tree, tree_key};
use super::fake_uploads::{BodyEnd, LengthlessPuts, Listings, Upload, drain, linger, multistatus, read_body};
use super::{WebdavVolume, connect_webdav_volume};
use crate::params::WebdavConnectionParams;

/// Quiet for 300 ms, then two probes of 1 s: gone at 2.3 s. The probe budget
/// stays generous for a loopback answer, so a loaded machine can't fake a loss.
pub(super) const SHORT: Timings = Timings {
    quiet: Duration::from_millis(300),
    probe_budget: Duration::from_secs(1),
    unanswered_limit: 2,
};

/// The length of every file the fake serves.
pub(super) const FILE_LEN: usize = 10;

/// What the fake server does right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Mode {
    /// A `Depth: 1` PROPFIND waits until this is off again.
    pub hold_listings: bool,
    /// `OPTIONS` (the watch's probe) gets an answer.
    pub answer_probes: bool,
    /// Nothing gets an answer: the black hole.
    pub silent: bool,
}

pub(super) const SERVING: Mode = Mode {
    hold_listings: false,
    answer_probes: true,
    silent: false,
};

/// A WebDAV server with one collection and the files the module doc lists.
pub(super) struct FakeDav {
    port: u16,
    mode: watch::Sender<Mode>,
    probes: Arc<AtomicUsize>,
    probes_asked: Arc<AtomicUsize>,
    tree: Arc<Mutex<Tree>>,
}

impl FakeDav {
    pub(super) async fn start() -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("binding the fake server");
        let port = listener.local_addr().expect("the fake server's address").port();
        let (mode, _) = watch::channel(SERVING);
        let probes = Arc::new(AtomicUsize::new(0));
        let probes_asked = Arc::new(AtomicUsize::new(0));
        let tree = Arc::new(Mutex::new(Tree::default()));
        let (serving, answered, shared) = (mode.clone(), Arc::clone(&probes), Arc::clone(&tree));
        let asked = Arc::clone(&probes_asked);
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let served = Served {
                    mode: serving.subscribe(),
                    probes: Arc::clone(&answered),
                    probes_asked: Arc::clone(&asked),
                    tree: Arc::clone(&shared),
                };
                tokio::spawn(answer(socket, served));
            }
        });
        Self {
            port,
            mode,
            probes,
            probes_asked,
            tree,
        }
    }

    /// Where it listens, for a front (`auth_gate.rs`) to pass requests on to.
    pub(super) fn port(&self) -> u16 {
        self.port
    }

    pub(super) fn set(&self, mode: Mode) {
        self.mode.send_replace(mode);
    }

    /// Puts a file holding `bytes` at `rel` under `/dav/tree/`.
    pub(super) fn put_file(&self, rel: &str, bytes: &[u8]) {
        self.tree().nodes.insert(tree_key(rel), Node::File(bytes.to_vec()));
    }

    /// The bytes of the file at `rel` under `/dav/tree/`, if there's one.
    pub(super) fn file(&self, rel: &str) -> Option<Vec<u8>> {
        self.stored(&tree_key(rel))
    }

    /// `Overwrite: F` counts for nothing from now on: a MOVE replaces.
    pub(super) fn ignore_overwrite(&self) {
        self.tree().ignores_overwrite = true;
    }

    /// `If-None-Match: *` counts from now on, as it does on httpd.
    pub(super) fn honor_if_none_match(&self) {
        self.tree().honors_if_none_match = true;
    }

    /// The account may add things and change nothing, from now on: every MOVE and
    /// DELETE is answered `status`.
    pub(super) fn only_add(&self, status: &'static str) {
        self.refuse_moves_onto("", status);
        self.tree().refuse_deletes = Some(status);
    }

    /// A `MKCOL` on a folder that's there answers 201 from now on, as rclone's does.
    pub(super) fn make_folders_twice(&self) {
        self.tree().makes_folders_twice = true;
    }

    /// Another client's doing: right before the server answers the next `MOVE`
    /// onto `rel`, a file holding `bytes` lands there. Once.
    pub(super) fn before_a_move_onto(&self, rel: &str, bytes: &[u8]) {
        self.tree().before_move = Some((tree_key(rel), bytes.to_vec()));
    }

    /// Puts a node at `rel` under `/dav/tree/`, a collection when `collection`.
    pub(super) fn put_node(&self, rel: &str, collection: bool) {
        self.tree().nodes.insert(tree_key(rel), Node::empty(collection));
    }

    /// What a `PUT` without a `Content-Length` gets from now on.
    pub(super) fn lengthless_puts(&self, policy: LengthlessPuts) {
        self.tree().lengthless_puts = policy;
    }

    /// Every `PUT` that names its length is read and answered `status` from now
    /// on, nothing stored.
    pub(super) fn refuse_known_lengths(&self, status: &'static str) {
        self.tree().refuse_known_lengths = Some(status);
    }

    /// Every `MKCOL` of an uploads collection is answered `status` from now on.
    pub(super) fn refuse_uploads_collections(&self, status: &'static str) {
        self.tree().refuse_uploads_collections = Some(status);
    }

    /// An assembling `MOVE` over an empty chunk that isn't the last is answered
    /// `status` from now on: S3 behind a Nextcloud, which refuses to complete an
    /// upload whose parts are too small.
    pub(super) fn refuse_to_assemble_empty_chunks(&self, status: &'static str) {
        self.tree().refuse_empty_chunks = Some(status);
    }

    /// How a listing in the tree is answered from now on.
    pub(super) fn listings(&self, policy: Listings) {
        self.tree().listings = policy;
    }

    /// Every `PUT` so far that reached its end one way or another, in order.
    pub(super) fn uploads(&self) -> Vec<Upload> {
        self.tree().uploads.clone()
    }

    /// How many body bytes of `PUT`s without a length have arrived so far.
    pub(super) fn lengthless_bytes(&self) -> usize {
        self.tree().lengthless_bytes
    }

    /// How many `method` requests the tree has answered.
    pub(super) fn requests(&self, method: &str) -> usize {
        self.tree().requests.iter().filter(|seen| *seen == method).count()
    }

    /// The method of every request the tree has answered, in order.
    pub(super) fn methods(&self) -> Vec<String> {
        self.tree().requests.clone()
    }

    /// The bytes of the file at `key` (a decoded URL path), if there's one.
    pub(super) fn stored(&self, key: &str) -> Option<Vec<u8>> {
        match self.tree().nodes.get(key) {
            Some(Node::File(bytes)) => Some(bytes.clone()),
            Some(Node::Collection) | None => None,
        }
    }

    /// Every node key under `prefix` (a decoded URL path), itself left out.
    pub(super) fn keys_under(&self, prefix: &str) -> Vec<String> {
        let inside = format!("{prefix}/");
        let tree = self.tree();
        tree.nodes
            .keys()
            .filter(|key| key.starts_with(&inside))
            .cloned()
            .collect()
    }

    /// Every node under `/dav/tree/`, as `rel` paths, collections with a
    /// trailing slash.
    pub(super) fn nodes(&self) -> Vec<String> {
        self.tree()
            .nodes
            .iter()
            .filter_map(|(key, node)| {
                let rel = key.strip_prefix(TREE)?.strip_prefix('/')?;
                Some(if node.is_collection() {
                    format!("{rel}/")
                } else {
                    rel.to_string()
                })
            })
            .collect()
    }

    /// Another client's doing: right after the server answers the next
    /// `method` at `rel`, each of `lands` appears (`(rel, collection)`). Once.
    pub(super) fn after(&self, method: &str, rel: &str, lands: &[(&str, bool)]) {
        let lands = lands
            .iter()
            .map(|(path, collection)| (tree_key(path), *collection))
            .collect();
        self.tree().after.push(Landing {
            method: method.to_string(),
            at: tree_key(rel),
            lands,
        });
    }

    /// Every MOVE under `/dav/tree/` whose destination contains `onto` is
    /// answered `status` from now on, the way a server that won't rename a
    /// folder answers.
    pub(super) fn refuse_moves_onto(&self, onto: &'static str, status: &'static str) {
        self.tree().refuse_moves = Some((onto, status));
    }

    fn tree(&self) -> std::sync::MutexGuard<'_, Tree> {
        self.tree
            .lock()
            .expect("fake tree poisoned: a cell panicked holding it")
    }

    pub(super) fn probes_answered(&self) -> usize {
        self.probes.load(Ordering::SeqCst)
    }

    /// How many `OPTIONS` have arrived, answered or not.
    pub(super) fn probes_asked(&self) -> usize {
        self.probes_asked.load(Ordering::SeqCst)
    }

    /// The store key the fake's volumes file account `test_user_1` under.
    pub(super) fn credential_service(&self) -> String {
        self.params().credential_service()
    }

    fn params(&self) -> WebdavConnectionParams {
        self.params_at("/dav")
    }

    fn params_at(&self, base: &str) -> WebdavConnectionParams {
        let base = Url::parse(&format!("http://127.0.0.1:{}{base}/", self.port)).expect("a valid URL");
        WebdavConnectionParams::new(base, "test_user_1", "/")
    }

    /// A volume on the small Nextcloud, rooted at its account's files.
    pub(super) async fn connected_as_nextcloud(&self) -> WebdavVolume {
        let store = InMemoryCredentials::new().with_entry(
            &self.credential_service(),
            Some("test_user_1"),
            "test_user_1",
            "secret",
        );
        self.connect(self.params_at(NEXTCLOUD_FILES), Arc::new(store)).await.0
    }

    /// A volume on the fake server, on the short ladder.
    pub(super) async fn connected(&self) -> (WebdavVolume, Arc<RecordingVolumeEvents>) {
        let store = InMemoryCredentials::new().with_entry(
            &self.credential_service(),
            Some("test_user_1"),
            "test_user_1",
            "secret",
        );
        self.connected_with(Arc::new(store)).await
    }

    /// The same, over a secret store the caller holds on to. The fake takes any
    /// password, so whatever a sign-in typed connects.
    pub(super) async fn connected_with(
        &self,
        credentials: Arc<dyn CredentialStore>,
    ) -> (WebdavVolume, Arc<RecordingVolumeEvents>) {
        self.connect(self.params(), credentials).await
    }

    async fn connect(
        &self,
        params: WebdavConnectionParams,
        credentials: Arc<dyn CredentialStore>,
    ) -> (WebdavVolume, Arc<RecordingVolumeEvents>) {
        let events = Arc::new(RecordingVolumeEvents::new());
        let host = VolumeHost::builder()
            .runtime(tokio::runtime::Handle::current())
            .events(Arc::clone(&events) as Arc<dyn VolumeEventSink>)
            .credentials(credentials)
            .build();
        let id = cmdr_fs::testing::test_volume_id("webdav-fake");
        let volume = connect_webdav_volume("fake", &id, params, host, CancellationToken::new())
            .await
            .expect("the fake server answers the connect probe");
        volume.set_silence_timings(SHORT);
        (volume, events)
    }
}

/// One request's line and the headers the fake reads.
pub(super) struct Request {
    pub(super) method: String,
    pub(super) path: String,
    pub(super) depth: Option<String>,
    pub(super) range_start: Option<usize>,
    pub(super) destination: Option<String>,
    pub(super) overwrite: Option<String>,
    pub(super) if_none_match: Option<String>,
    /// A `PUT`'s body.
    pub(super) upload: Option<Upload>,
    /// Held by a `PUT` until it's answered or cut off ([`Tree::bodies`]).
    pub(super) reading: Option<OwnedRwLockReadGuard<()>>,
}

/// What one connection's handler shares with the server.
struct Served {
    mode: watch::Receiver<Mode>,
    probes: Arc<AtomicUsize>,
    probes_asked: Arc<AtomicUsize>,
    tree: Arc<Mutex<Tree>>,
}

/// One connection, one request, `Connection: close`.
async fn answer(mut socket: TcpStream, served: Served) {
    let Served {
        mut mode,
        probes,
        probes_asked,
        tree,
    } = served;
    let Some(request) = read_request(&mut socket, &tree).await else {
        return;
    };
    if request.method == "OPTIONS" {
        probes_asked.fetch_add(1, Ordering::SeqCst);
    }
    let now = *mode.borrow_and_update();
    if now.silent || (request.method == "OPTIONS" && !now.answer_probes) {
        // Hold the socket open and say nothing, for as long as the client waits.
        std::future::pending::<()>().await;
    }
    if in_the_tree(&request.path) {
        if request.method == "DELETE" {
            let bodies = Arc::clone(&locked(&tree).bodies);
            drop(bodies.write_owned().await);
        }
        let unread = request
            .upload
            .as_ref()
            .is_some_and(|upload| upload.end == BodyEnd::Unread);
        let answered = locked(&tree).answer(&request);
        drop(request.reading);
        let Some((status, body)) = answered else {
            return;
        };
        if request.method == "PROPFIND" && locked(&tree).listings == Listings::Held {
            std::future::pending::<()>().await;
        }
        let stays_open = matches!(
            locked(&tree).lengthless_puts,
            LengthlessPuts::RefusesAndStaysOpen | LengthlessPuts::AnswersEarly
        );
        if unread && stays_open {
            let open = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\n\r\n");
            let _ = socket.write_all(open.as_bytes()).await;
            drain(&mut socket).await;
            return;
        }
        respond(&mut socket, status, &body).await;
        if unread {
            linger(&mut socket).await;
        }
        return;
    }
    match (request.method.as_str(), request.depth.as_deref()) {
        ("OPTIONS", _) => {
            probes.fetch_add(1, Ordering::SeqCst);
            respond(&mut socket, "200 OK", "").await;
        }
        ("PROPFIND", Some("1")) => {
            let _ = mode.wait_for(|mode| !mode.hold_listings).await;
            respond(&mut socket, "207 Multi-Status", &multistatus(true)).await;
        }
        ("PROPFIND", _) => respond(&mut socket, "207 Multi-Status", &multistatus(false)).await,
        ("GET", _) => match request.path.as_str() {
            "/dav/slow.txt" => trickle(&mut socket).await,
            "/dav/nolength.txt" => without_length(&mut socket, request.range_start, FILE_LEN).await,
            "/dav/cut.txt" => without_length(&mut socket, request.range_start, 3).await,
            _ => respond(&mut socket, "404 Not Found", "").await,
        },
        _ => respond(&mut socket, "405 Method Not Allowed", "").await,
    }
}

/// `slow.txt`: ten bytes, one every 300 ms, so 3 s of a body that never stops
/// moving.
async fn trickle(socket: &mut TcpStream) {
    let head = "HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\n";
    let _ = socket.write_all(head.as_bytes()).await;
    for byte in b"slow bytes" {
        // allowed-test-sleep: this IS the slow server; its pace is what the cell is about.
        tokio::time::sleep(Duration::from_millis(300)).await;
        if socket.write_all(&[*byte]).await.is_err() {
            return;
        }
    }
}

/// A `FILE_LEN`-byte file answered close-delimited with no `Content-Length`,
/// from `range_start` when the GET asked for a range, and no more than
/// `send_at_most` bytes of it.
async fn without_length(socket: &mut TcpStream, range_start: Option<usize>, send_at_most: usize) {
    let (status, content_range, from) = match range_start {
        Some(start) => (
            "206 Partial Content",
            format!("Content-Range: bytes {start}-{}/{FILE_LEN}\r\n", FILE_LEN - 1),
            start,
        ),
        None => ("200 OK", String::new(), 0),
    };
    let body = "x".repeat(FILE_LEN.saturating_sub(from).min(send_at_most));
    let reply = format!("HTTP/1.1 {status}\r\n{content_range}Connection: close\r\n\r\n{body}");
    let _ = socket.write_all(reply.as_bytes()).await;
    let _ = socket.shutdown().await;
}

fn locked(tree: &Mutex<Tree>) -> std::sync::MutexGuard<'_, Tree> {
    tree.lock().expect("fake tree poisoned: a cell panicked holding it")
}

/// The request's line and the headers the fake reads, and a `PUT`'s body (any
/// other is read and dropped).
async fn read_request(socket: &mut TcpStream, tree: &Mutex<Tree>) -> Option<Request> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(end) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            break end + 4;
        }
        let read = socket.read(&mut chunk).await.ok().filter(|&read| read > 0)?;
        buffer.extend_from_slice(&chunk[..read]);
    };
    let head = String::from_utf8_lossy(&buffer[..head_end]).into_owned();
    let mut line = head.lines().next()?.split_whitespace();
    let method = line.next()?.to_string();
    let path = line.next()?.to_string();
    let header = |name: &str| {
        head.lines().skip(1).find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.trim().eq_ignore_ascii_case(name).then(|| value.trim().to_string())
        })
    };
    let declared: Option<usize> = header("content-length").and_then(|v| v.parse().ok());
    let chunked = header("transfer-encoding").is_some_and(|coding| coding.eq_ignore_ascii_case("chunked"));
    let (policy, bodies) = {
        let tree = locked(tree);
        (tree.lengthless_puts, Arc::clone(&tree.bodies))
    };
    let reading = match method.as_str() {
        "PUT" => Some(bodies.read_owned().await),
        _ => None,
    };
    let unread = matches!(
        policy,
        LengthlessPuts::Refuses(_)
            | LengthlessPuts::RefusesAndStaysOpen
            | LengthlessPuts::Drops
            | LengthlessPuts::AnswersEarly
    );
    let upload = if method == "PUT" && declared.is_none() && unread {
        Upload {
            declared,
            bytes: Vec::new(),
            end: BodyEnd::Unread,
        }
    } else {
        let arrived = |bytes: usize| locked(tree).lengthless_bytes += bytes;
        read_body(socket, buffer.split_off(head_end), declared, chunked, arrived).await
    };
    if method != "PUT" && upload.end == BodyEnd::CutOff {
        return None;
    }
    let range_start = header("range").and_then(|range| range.strip_prefix("bytes=")?.split_once('-')?.0.parse().ok());
    Some(Request {
        path,
        depth: header("depth"),
        range_start,
        destination: header("destination"),
        overwrite: header("overwrite"),
        if_none_match: header("if-none-match"),
        upload: (method == "PUT").then_some(upload),
        reading,
        method,
    })
}

async fn respond(socket: &mut TcpStream, status: &str, body: &str) {
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/xml; charset=utf-8\r\nX-User-Id: test_user_1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = socket.write_all(reply.as_bytes()).await;
    let _ = socket.shutdown().await;
}
