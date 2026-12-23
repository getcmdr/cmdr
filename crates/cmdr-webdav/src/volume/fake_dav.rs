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
//! `fake_uploads.rs`).
//!
//! Under `/remote.php/dav/` the same tree is a small Nextcloud, for
//! [`FakeDav::connected_as_nextcloud`]: it names the account in `X-User-Id`, and
//! a MOVE of an uploads collection's `.file` assembles its chunks.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::host::credentials::{CredentialStore, InMemoryCredentials};
use cmdr_fs::volume::host::events::{RecordingVolumeEvents, VolumeEventSink};
use cmdr_fs::volume::liveness::Timings;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedRwLockReadGuard, RwLock, watch};
use tokio_util::sync::CancellationToken;
use url::Url;

use super::fake_uploads::{BodyEnd, LengthlessPuts, Listings, Upload, drain, linger, multistatus, read_body, row};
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

/// The account's files on the small Nextcloud, where its volumes are rooted.
const NEXTCLOUD_FILES: &str = "/remote.php/dav/files/test_user_1";

/// The account's uploads home there.
const NEXTCLOUD_UPLOADS: &str = "/remote.php/dav/uploads/test_user_1";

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
struct Request {
    method: String,
    path: String,
    depth: Option<String>,
    range_start: Option<usize>,
    destination: Option<String>,
    overwrite: Option<String>,
    /// A `PUT`'s body.
    upload: Option<Upload>,
    /// Held by a `PUT` until it's answered or cut off ([`Tree::bodies`]).
    reading: Option<OwnedRwLockReadGuard<()>>,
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

/// Where the writable tree lives, decoded and with no trailing slash.
const TREE: &str = "/dav/tree";

/// Where the small Nextcloud lives: its files, and its uploads home.
const NEXTCLOUD: &str = "/remote.php/dav";

/// Whether the tree answers for the request path `path`.
fn in_the_tree(path: &str) -> bool {
    let path = decoded(path);
    path.starts_with(TREE) || path.starts_with(NEXTCLOUD)
}

/// `rel` under the tree, as a node key.
fn tree_key(rel: &str) -> String {
    format!("{TREE}/{}", rel.trim_matches('/'))
}

/// A request path as a node key: percent-decoded, trailing slash dropped.
fn decoded(path: &str) -> String {
    percent_encoding::percent_decode_str(path)
        .decode_utf8_lossy()
        .trim_end_matches('/')
        .to_string()
}

/// What sits at one name.
#[derive(Debug, Clone)]
pub(super) enum Node {
    Collection,
    File(Vec<u8>),
}

impl Node {
    fn empty(collection: bool) -> Self {
        if collection {
            Self::Collection
        } else {
            Self::File(Vec::new())
        }
    }

    fn is_collection(&self) -> bool {
        matches!(self, Self::Collection)
    }
}

/// The writable tree: what's on the "disk", and what another client does to it.
struct Tree {
    /// Every node by key.
    nodes: BTreeMap<String, Node>,
    /// What lands after which request, each once.
    after: Vec<Landing>,
    /// `(onto, status)`: a MOVE whose destination contains `onto` is answered
    /// `status` instead.
    refuse_moves: Option<(&'static str, &'static str)>,
    lengthless_puts: LengthlessPuts,
    refuse_known_lengths: Option<&'static str>,
    refuse_uploads_collections: Option<&'static str>,
    refuse_empty_chunks: Option<&'static str>,
    listings: Listings,
    uploads: Vec<Upload>,
    lengthless_bytes: usize,
    /// Every `PUT` whose body is still being read holds this, and a DELETE waits
    /// for them: so one sent after a cut-off upload finds what that one left,
    /// ❌ never races it (a real server's late landing is
    /// `cut_off_write_may_land_late`'s, not a cell's here).
    bodies: Arc<RwLock<()>>,
    /// The method of every request answered.
    requests: Vec<String>,
}

/// Once the next `method` at the node `at` is answered, `lands` appear
/// (`(key, collection)`).
struct Landing {
    method: String,
    at: String,
    lands: Vec<(String, bool)>,
}

impl Default for Tree {
    fn default() -> Self {
        let homes = [TREE, NEXTCLOUD_FILES, NEXTCLOUD_UPLOADS];
        Self {
            nodes: homes.map(|home| (home.to_string(), Node::Collection)).into(),
            after: Vec::new(),
            refuse_moves: None,
            lengthless_puts: LengthlessPuts::Stores,
            refuse_known_lengths: None,
            refuse_uploads_collections: None,
            refuse_empty_chunks: None,
            listings: Listings::Whole,
            uploads: Vec::new(),
            lengthless_bytes: 0,
            bodies: Arc::new(RwLock::new(())),
            requests: Vec::new(),
        }
    }
}

impl Tree {
    /// Answers `request`, then lets whatever was scripted to land after it land.
    /// `None` for a connection that just closes.
    fn answer(&mut self, request: &Request) -> Option<(&'static str, String)> {
        let at = decoded(&request.path);
        self.requests.push(request.method.clone());
        let answered = match request.method.as_str() {
            "PROPFIND" if self.listings == Listings::Dropped => return None,
            "PROPFIND" => self.propfind(&at, request.depth.as_deref() == Some("1")),
            "MKCOL" if self.nodes.contains_key(&at) => ("405 Method Not Allowed", String::new()),
            "MKCOL" | "PUT" if !self.nodes.contains_key(parent(&at)) => ("409 Conflict", String::new()),
            "MKCOL" if at.starts_with(NEXTCLOUD_UPLOADS) && self.refuse_uploads_collections.is_some() => {
                (self.refuse_uploads_collections?, String::new())
            }
            "MKCOL" => {
                self.nodes.insert(at.clone(), Node::Collection);
                ("201 Created", String::new())
            }
            "PUT" => (self.put(&at, request)?, String::new()),
            "DELETE" if self.take(&at).is_empty() => ("404 Not Found", String::new()),
            "DELETE" => ("204 No Content", String::new()),
            "MOVE" => (self.move_node(&at, request), String::new()),
            _ => ("405 Method Not Allowed", String::new()),
        };
        if let Some(index) = self
            .after
            .iter()
            .position(|landing| landing.method == request.method && landing.at == at)
        {
            let lands = self.after.remove(index).lands;
            self.nodes.extend(
                lands
                    .into_iter()
                    .map(|(key, collection)| (key, Node::empty(collection))),
            );
        }
        Some(answered)
    }

    /// Stores a `PUT`'s body, as the policy has it for one without a length.
    ///
    /// ❗ A body the client cut off is kept as far as it came, unanswered: what
    /// rclone and Nextcloud do, and the server that shows whether the volume
    /// cleans up after itself.
    fn put(&mut self, at: &str, request: &Request) -> Option<&'static str> {
        let upload = request.upload.clone()?;
        let (declared, end, mut bytes) = (upload.declared, upload.end, upload.bytes.clone());
        self.uploads.push(upload);
        if declared.is_none() {
            match self.lengthless_puts {
                LengthlessPuts::Refuses(status) => return Some(status),
                LengthlessPuts::RefusesAndStaysOpen => return Some("411 Length Required"),
                LengthlessPuts::Drops => return None,
                LengthlessPuts::Keeps(most) => bytes.truncate(most),
                LengthlessPuts::Stores | LengthlessPuts::AnswersEarly => {}
            }
        } else if let Some(status) = self.refuse_known_lengths {
            return Some(status);
        }
        self.nodes.insert(at.to_string(), Node::File(bytes));
        (end != BodyEnd::CutOff).then_some("201 Created")
    }

    fn propfind(&self, at: &str, with_children: bool) -> (&'static str, String) {
        if let Listings::Refused(status) = self.listings {
            return (status, String::new());
        }
        let hides_lengths = self.listings == Listings::WithoutLengths;
        let Some(node) = self.nodes.get(at) else {
            return ("404 Not Found", String::new());
        };
        let mut rows = vec![row(at, node, hides_lengths)];
        if node.is_collection() && with_children {
            let inside = format!("{at}/");
            rows.extend(
                self.nodes
                    .iter()
                    .filter(|(key, _)| key.strip_prefix(&inside).is_some_and(|rest| !rest.contains('/')))
                    .map(|(key, node)| row(&self.listings.key_of(key), node, hides_lengths)),
            );
        }
        let body = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><D:multistatus xmlns:D=\"DAV:\">{}</D:multistatus>",
            rows.concat()
        );
        ("207 Multi-Status", body)
    }

    /// Removes `at` and everything under it, and hands them back.
    fn take(&mut self, at: &str) -> Vec<(String, Node)> {
        let inside = format!("{at}/");
        let keys: Vec<String> = self
            .nodes
            .keys()
            .filter(|key| *key == at || key.starts_with(&inside))
            .cloned()
            .collect();
        keys.into_iter()
            .filter_map(|key| self.nodes.remove(&key).map(|node| (key, node)))
            .collect()
    }

    fn move_node(&mut self, at: &str, request: &Request) -> &'static str {
        let Some(to) = request
            .destination
            .as_deref()
            .and_then(|destination| Url::parse(destination).ok())
            .map(|url| decoded(url.path()))
        else {
            return "400 Bad Request";
        };
        if let Some((onto, status)) = self.refuse_moves
            && to.contains(onto)
        {
            return status;
        }
        if at.ends_with("/.file") {
            return self.assemble(parent(at), &to);
        }
        if !self.nodes.contains_key(at) {
            return "404 Not Found";
        }
        if !self.nodes.contains_key(parent(&to)) {
            return "409 Conflict";
        }
        let replaced = self.nodes.contains_key(&to);
        if replaced {
            if request.overwrite.as_deref() == Some("F") {
                return "412 Precondition Failed";
            }
            self.take(&to);
        }
        for (key, node) in self.take(at) {
            self.nodes.insert(format!("{to}{}", &key[at.len()..]), node);
        }
        if replaced { "204 No Content" } else { "201 Created" }
    }

    /// Puts the chunks of the uploads collection `upload` together at `to`, in
    /// name order, and drops the collection.
    fn assemble(&mut self, upload: &str, to: &str) -> &'static str {
        let inside = format!("{upload}/");
        let chunks = self.nodes.iter().filter(|(key, _)| key.starts_with(&inside));
        let empty: Vec<bool> = chunks
            .map(|(_, node)| matches!(node, Node::File(bytes) if bytes.is_empty()))
            .collect();
        if let (Some(status), Some((_, all_but_the_last))) = (self.refuse_empty_chunks, empty.split_last())
            && all_but_the_last.contains(&true)
        {
            return status;
        }
        let chunks = self.take(upload);
        if chunks.is_empty() {
            return "404 Not Found";
        }
        let bytes = chunks
            .into_iter()
            .filter_map(|(_, node)| match node {
                Node::File(bytes) => Some(bytes),
                Node::Collection => None,
            })
            .collect::<Vec<_>>()
            .concat();
        self.nodes.insert(to.to_string(), Node::File(bytes));
        "201 Created"
    }
}

fn parent(key: &str) -> &str {
    key.rsplit_once('/').map_or("", |(parent, _)| parent)
}
