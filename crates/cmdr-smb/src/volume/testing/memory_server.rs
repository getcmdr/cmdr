//! An SMB server inside the test process: real SMB 2.1 frames on a loopback port,
//! files in memory. For what has to run without Docker, and above all for what no
//! container can do: stop at a chosen request, with or without having performed it,
//! for as long as a test needs, and say how many connections are open right now.
//!
//! It speaks what `SmbVolume` sends for listings, `stat`s, streamed and one-frame
//! reads and writes, renames, deletes, folders, and copies it makes itself. ❌ Not a
//! stand-in for the Docker suites on anything a real server decides (signing,
//! encryption, DFS, xattrs, whether and how fast it copies for itself, sharing modes,
//! change events): it signs nobody, answers every login as a guest, and never reports a
//! change.
//!
//! It also knows which bytes a client asked it to put on its disk
//! ([`MemorySmbServer::on_its_disk`]), which no container shows.
//!
//! ❗ [`HeldRequest`] is how a test gets a moment in the middle of an operation:
//! wait until the request is reached, act, and let it go. No sleeps.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use smb2::pack::FileTime;
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

mod client;

const ATTRIBUTE_DIRECTORY: u32 = 0x10;
const ATTRIBUTE_ARCHIVE: u32 = 0x20;
/// Every file's dates until a client stamps it: 2024-01-01T00:00:00Z.
const EPOCH_2024: FileTime = FileTime(133_485_408_000_000_000);

/// The requests a test can stop the server at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeldRequest {
    /// Reading a file's bytes, one per chunk.
    Read,
    /// Writing a file's bytes, one per chunk.
    Write,
    /// Renaming, which is also how a staged write takes its real name.
    Rename,
    /// Deleting a file, a folder, or a link.
    Delete,
    /// Closing a handle.
    Close,
    /// Opening a file or a folder, or creating one.
    Open,
}

/// A way a server treats small writes that a test turns on ([`MemorySmbServer::now`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Rule {
    /// A folder people may add files to and nothing else: an open that asks for the right to
    /// delete is refused.
    NoDeleteRights,
    /// It grants that right and then refuses the rename.
    RefusesRenames,
    /// It refuses every new file.
    ReadOnly,
    /// It stores half of each WRITE's bytes, and says so.
    CutsWritesShort,
    /// It refuses to delete through an open handle.
    KeepsFailedFiles,
    /// It takes that delete, then refuses the CLOSE that carries it out.
    RefusesToCloseADelete,
    /// It hasn't noticed yet that a client went, and keeps that client's files open: an open that
    /// asks for the right to delete is told the file is in use.
    KeepsLostFilesOpen,
    /// It answers 0 for every file's index number.
    NumbersNoFiles,
}

/// Which side of a held request the server stops on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoldAt {
    /// Nothing has happened yet, and nothing does if the client hangs up. ❗ Unless
    /// the same frame already created the file: a server carries a frame out or doesn't, so
    /// it never leaves one empty that way.
    BeforeItHappens,
    /// It's done, and only its answer is missing.
    BeforeTheAnswer,
}

/// A stop a test armed ([`MemorySmbServer::hold`]). Dropping it lets the request go.
pub struct Hold {
    point: Arc<HoldPoint>,
}

struct HoldPoint {
    request: HeldRequest,
    /// Only a request on a path holding this counts, so a file's staging name counts with
    /// the file. Empty counts every one.
    path_part: String,
    at: HoldAt,
    /// How many more requests to let through before stopping one.
    skip: AtomicUsize,
    reached: tokio::sync::Semaphore,
    released: tokio_util::sync::CancellationToken,
}

impl Hold {
    /// Returns once the server has stopped at the request.
    pub async fn reached(&self) {
        self.point
            .reached
            .acquire()
            .await
            .expect("the semaphore is never closed")
            .forget();
    }

    /// Lets the request go on, and every later one.
    pub fn release(&self) {
        self.point.released.cancel();
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.release();
    }
}

struct Node {
    id: u64,
    /// `None` for a folder.
    data: Option<Vec<u8>>,
    created: FileTime,
    modified: FileTime,
    /// Whether nothing changed the bytes since the last FLUSH: what a server that loses
    /// power keeps.
    on_disk: bool,
}

impl Node {
    fn attributes(&self) -> u32 {
        match self.data {
            Some(_) => ATTRIBUTE_ARCHIVE,
            None => ATTRIBUTE_DIRECTORY,
        }
    }

    fn size(&self) -> u64 {
        self.data.as_ref().map_or(0, |data| data.len() as u64)
    }
}

/// One share: every entry under its `/`-separated path, the root under `""`.
type Tree = BTreeMap<String, Node>;

struct Shared {
    shares: Mutex<HashMap<String, Tree>>,
    next_id: AtomicU64,
    holds: Mutex<Vec<Arc<HoldPoint>>>,
    refuses_flushes: AtomicBool,
    rules: Mutex<HashSet<Rule>>,
    /// How many opens a [`Rule`] refused.
    refused_opens: AtomicUsize,
    /// The first field of the GUID NEGOTIATE answers with; `0` is no GUID at all.
    guid: AtomicU32,
    connections_opened: AtomicUsize,
    open: tokio::sync::watch::Sender<usize>,
    /// Ends every connection there is; a restart leaves a fresh one for those to come.
    running: Mutex<tokio_util::sync::CancellationToken>,
    /// Taken by a restart, so nobody new gets in before it's over.
    door: tokio::sync::Mutex<()>,
    top_listings: AtomicUsize,
    whole_drives: AtomicBool,
}

/// What a share serves: a disk with files on it, or the empty folder it'd be mounted on
/// ([`MemorySmbServer::restart_serving`]).
pub struct Disk(Tree);

impl Disk {
    /// Every path on it, folders included, in order.
    pub fn paths(&self) -> Vec<String> {
        self.0.keys().filter(|path| !path.is_empty()).cloned().collect()
    }

    /// The bytes of the file at `path`, or `None` when no file is there.
    pub fn file(&self, path: &str) -> Option<Vec<u8>> {
        self.0.get(path)?.data.clone()
    }
}

/// The server. Dropping it stops the listener; connections close with their clients.
pub struct MemorySmbServer {
    port: u16,
    shared: Arc<Shared>,
    listener: JoinHandle<()>,
}

impl MemorySmbServer {
    /// Starts a server offering `shares`, each empty, on a free loopback port.
    pub async fn start(shares: &[&str]) -> Self {
        let shared = Arc::new(Shared {
            shares: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            holds: Mutex::new(Vec::new()),
            refuses_flushes: AtomicBool::new(false),
            rules: Mutex::default(),
            refused_opens: AtomicUsize::new(0),
            guid: AtomicU32::new(0),
            connections_opened: AtomicUsize::new(0),
            open: tokio::sync::watch::Sender::new(0),
            running: Mutex::default(),
            door: tokio::sync::Mutex::default(),
            top_listings: AtomicUsize::new(0),
            whole_drives: AtomicBool::new(false),
        });
        for share in shares {
            let root = shared.node(None);
            let tree = Tree::from([(String::new(), root)]);
            shared.shares.lock_ignore_poison().insert((*share).to_string(), tree);
        }
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("a free loopback port for the in-memory SMB server");
        let port = listener.local_addr().expect("the port it got").port();
        let accepting = Arc::clone(&shared);
        let listener = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                ask_if_still_there(&stream);
                let _open_door = accepting.door.lock().await;
                accepting.connections_opened.fetch_add(1, Ordering::SeqCst);
                accepting.open.send_modify(|open| *open += 1);
                let shared = Arc::clone(&accepting);
                let running = shared.running.lock_ignore_poison().clone();
                tokio::spawn(async move {
                    // allowed-discarded-outcome: a restart and a client leaving end it alike
                    let _ = running.run_until_cancelled(client::serve(&shared, stream)).await;
                    shared.open.send_modify(|open| *open -= 1);
                });
            }
        });
        Self { port, shared, listener }
    }

    /// The loopback port to dial, on `127.0.0.1`, as a guest.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Puts a file on `share`, and the folders above it.
    pub fn put_file(&self, share: &str, path: &str, data: &[u8]) {
        let node = self.shared.node(Some(data.to_vec()));
        self.put(share, path, node);
    }

    /// Puts a folder on `share`, and the folders above it.
    pub fn put_folder(&self, share: &str, path: &str) {
        let node = self.shared.node(None);
        self.put(share, path, node);
    }

    fn put(&self, share: &str, path: &str, node: Node) {
        let mut shares = self.shared.shares.lock_ignore_poison();
        let tree = shares.get_mut(share).expect("a share this server offers");
        let mut above = parent_of(path);
        while !above.is_empty() {
            tree.entry(above.to_string()).or_insert_with(|| self.shared.node(None));
            above = parent_of(above);
        }
        tree.insert(path.to_string(), node);
    }

    /// The bytes of the file at `path` on `share`, or `None` when no file is there.
    pub fn file(&self, share: &str, path: &str) -> Option<Vec<u8>> {
        self.shared
            .shares
            .lock_ignore_poison()
            .get(share)?
            .get(path)?
            .data
            .clone()
    }

    /// Whether the file at `path` on `share` would outlast a power cut: a FLUSH came after
    /// its last write. `false` when no file is there.
    pub fn on_its_disk(&self, share: &str, path: &str) -> bool {
        let shares = self.shared.shares.lock_ignore_poison();
        shares
            .get(share)
            .and_then(|tree| tree.get(path))
            .is_some_and(|node| node.data.is_some() && node.on_disk)
    }

    /// Names itself with a GUID of its own from the next NEGOTIATE on, as every real server does.
    pub fn identify_as(&self, guid: u32) {
        self.shared.guid.store(guid, Ordering::SeqCst);
    }

    /// Restarts: every connection ends, and `share` serves `disk` from then on. Answers what it
    /// served before. The address, the name, and the GUID stay, as a NAS's do.
    pub async fn restart_serving(&self, share: &str, disk: Disk) -> Disk {
        let _closed_door = self.end_every_connection().await;
        let mut shares = self.shared.shares.lock_ignore_poison();
        Disk(
            shares
                .insert(share.to_string(), disk.0)
                .expect("a share this server offers"),
        )
    }

    /// ❗ Waits them out, so none of them answers from what the server has after the restart.
    async fn end_every_connection(&self) -> tokio::sync::MutexGuard<'_, ()> {
        let closed_door = self.shared.door.lock().await;
        std::mem::take(&mut *self.shared.running.lock_ignore_poison()).cancel();
        let _ = self.shared.open.subscribe().wait_for(|open| *open == 0).await;
        closed_door
    }

    /// The empty folder a share's disk is mounted on, which is what a NAS serves until then.
    pub fn empty_disk(&self) -> Disk {
        Disk(Tree::from([(String::new(), self.shared.node(None))]))
    }

    /// Restarts with everything as it was.
    pub async fn restart(&self) {
        drop(self.end_every_connection().await);
    }

    /// Lists a share's top folder without `.` from now on, as Windows does where the share is a
    /// whole drive.
    pub fn share_whole_drives(&self) {
        self.shared.whole_drives.store(true, Ordering::SeqCst);
    }

    /// How many times a client listed the top folder of any share.
    pub fn top_listings(&self) -> usize {
        self.shared.top_listings.load(Ordering::SeqCst)
    }

    /// Refuses every FLUSH from now on, as a server whose disk is full does.
    pub fn refuse_flushes(&self) {
        self.shared.refuses_flushes.store(true, Ordering::SeqCst);
    }

    /// Goes by `rule` from now on.
    pub fn now(&self, rule: Rule) {
        self.shared.rules.lock_ignore_poison().insert(rule);
    }

    /// Stops going by `rule`.
    pub fn no_longer(&self, rule: Rule) {
        self.shared.rules.lock_ignore_poison().remove(&rule);
    }

    /// How many opens it refused because of a [`Rule`].
    pub fn refused_opens(&self) -> usize {
        self.shared.refused_opens.load(Ordering::SeqCst)
    }

    /// When the file at `path` on `share` says it was last changed, in whole seconds since
    /// 1970. `None` when nothing is there.
    pub fn modified_secs(&self, share: &str, path: &str) -> Option<u64> {
        const SECS_1601_TO_1970: u64 = 11_644_473_600;
        let shares = self.shared.shares.lock_ignore_poison();
        let ticks = shares.get(share)?.get(path)?.modified.0;
        Some(ticks / 10_000_000 - SECS_1601_TO_1970)
    }

    /// Every path on `share`, folders included, in order.
    pub fn paths(&self, share: &str) -> Vec<String> {
        self.shared
            .shares
            .lock_ignore_poison()
            .get(share)
            .map(|tree| tree.keys().filter(|path| !path.is_empty()).cloned().collect())
            .unwrap_or_default()
    }

    /// Stops the server at the request after the next `skip` of its kind on a path
    /// ending in `path_part` (empty for any path).
    #[must_use = "dropping the hold lets the request go"]
    pub fn hold(&self, request: HeldRequest, path_part: &str, skip: usize, at: HoldAt) -> Hold {
        let point = Arc::new(HoldPoint {
            request,
            path_part: path_part.to_string(),
            at,
            skip: AtomicUsize::new(skip),
            reached: tokio::sync::Semaphore::new(0),
            released: tokio_util::sync::CancellationToken::new(),
        });
        self.shared.holds.lock_ignore_poison().push(Arc::clone(&point));
        Hold { point }
    }

    /// How many connections clients have opened since the start.
    pub fn connections_opened(&self) -> usize {
        self.shared.connections_opened.load(Ordering::SeqCst)
    }

    /// How many connections are open right now.
    pub fn open_connections(&self) -> usize {
        *self.shared.open.borrow()
    }

    /// Returns once no connection is open. ❗ That's the server's side of it: the client let go
    /// earlier, up to a second or two when the system lost its hang-up ([`ask_if_still_there`]).
    pub async fn all_connections_closed(&self) {
        let mut open = self.shared.open.subscribe();
        let _ = open.wait_for(|open| *open == 0).await;
    }
}

impl Drop for MemorySmbServer {
    fn drop(&mut self) {
        self.listener.abort();
    }
}

impl Shared {
    fn goes_by(&self, rule: Rule) -> bool {
        self.rules.lock_ignore_poison().contains(&rule)
    }

    fn node(&self, data: Option<Vec<u8>>) -> Node {
        Node {
            id: self.next_id.fetch_add(1, Ordering::Relaxed),
            data,
            created: EPOCH_2024,
            modified: EPOCH_2024,
            on_disk: true,
        }
    }

    /// The armed stop `request` on `path` meets on side `at`, if any.
    fn stop_at(&self, request: HeldRequest, path: &str, at: HoldAt) -> Option<Arc<HoldPoint>> {
        let mut holds = self.holds.lock_ignore_poison();
        holds.retain(|hold| !hold.released.is_cancelled());
        holds
            .iter()
            .find(|hold| {
                hold.request == request
                    && hold.at == at
                    && path.contains(&hold.path_part)
                    && hold
                        .skip
                        .try_update(Ordering::AcqRel, Ordering::Acquire, |left| left.checked_sub(1))
                        .is_err()
            })
            .cloned()
    }
}

/// Has the system ask the client of a connection that went quiet whether it's still there, as
/// real servers do.
///
/// ❗ Without it, a client that's gone can count as connected for good (#2586). When one closes
/// its socket with an answer unread and a frame still on its way, which is what switching a
/// share off does to a running copy, macOS now and then never tells the other end: the
/// client's socket is gone, and this one stays ESTABLISHED (verified on macOS 27.0.1 with two
/// plain sockets, 13 of 400 closes, 2026-12-27). The question then gets a reset for an answer.
fn ask_if_still_there(client: &TcpStream) {
    let often = socket2::TcpKeepalive::new()
        .with_time(Duration::from_secs(1))
        .with_interval(Duration::from_secs(1));
    // A client that's gone already can refuse the option (macOS answers EINVAL), and its
    // connection ends by itself.
    let _ = socket2::SockRef::from(client).set_tcp_keepalive(&often);
}

fn parent_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

fn name_of(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

#[cfg(test)]
mod tests {
    use super::super::{MountAnchor, SmbConnectionParams, SmbVolume, connect_smb_volume};
    use super::*;
    use cmdr_fs::app_path::AppPath;
    use cmdr_fs::app_path::PathFlavor;
    use cmdr_fs::volume::host::VolumeHost;
    use cmdr_fs::volume::{Volume, VolumeError};
    use tokio::io::AsyncWriteExt;

    async fn connected(server: &MemorySmbServer) -> SmbVolume {
        connect_smb_volume(
            "docs",
            MountAnchor::at_share_root("/Volumes/docs"),
            &cmdr_fs::testing::test_volume_id("smb-memory-server-docs"),
            SmbConnectionParams::new("127.0.0.1", "docs", server.port(), None, None),
            VolumeHost::detached(),
        )
        .await
        .expect("a guest gets in")
    }

    fn at(path: &str) -> cmdr_fs::app_path::AppPathBuf {
        cmdr_fs::app_path::AppPathBuf::parse(path, PathFlavor::Posix).expect("a test path")
    }

    /// The stand-in answers what the backend asks a real server: a listing, a read, a
    /// write, a rename that won't replace, one that does, and a delete.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_backend_reads_and_changes_files_on_it() {
        let server = MemorySmbServer::start(&["docs"]).await;
        server.put_file("docs", "trips/plan.txt", b"plan");
        server.put_file("docs", "trips/old.txt", b"old");
        let share = connected(&server).await;
        let trips = at("/Volumes/docs/trips");

        let rows = share.list_directory(&trips, None).await.expect("lists");
        let names: Vec<_> = rows.iter().map(|row| row.name.wire()).collect();
        assert_eq!(names, ["old.txt", "plan.txt"]);
        assert_eq!(
            share
                .get_metadata(&at("/Volumes/docs/trips/plan.txt"))
                .await
                .unwrap()
                .size,
            Some(4)
        );

        share
            .create_file(&at("/Volumes/docs/trips/new.txt"), b"new")
            .await
            .expect("creates");
        assert_eq!(server.file("docs", "trips/new.txt").as_deref(), Some(&b"new"[..]));

        let (new, old) = (at("/Volumes/docs/trips/new.txt"), at("/Volumes/docs/trips/old.txt"));
        let refused = share.rename(&new, &old, false).await;
        assert!(matches!(refused, Err(VolumeError::AlreadyExists(_))), "{refused:?}");
        share.rename(&new, &old, true).await.expect("replaces");
        assert_eq!(server.file("docs", "trips/old.txt").as_deref(), Some(&b"new"[..]));

        share.delete(&old).await.expect("deletes");
        assert_eq!(server.paths("docs"), ["trips", "trips/plan.txt"]);
        let gone: &AppPath = &old;
        assert!(matches!(share.get_metadata(gone).await, Err(VolumeError::NotFound(_))));
    }

    /// A held request hasn't happened (or has, without its answer), and the client
    /// hanging up ends it there.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_held_request_stops_on_the_side_it_was_told_to() {
        for (at_side, renamed) in [(HoldAt::BeforeItHappens, false), (HoldAt::BeforeTheAnswer, true)] {
            let server = MemorySmbServer::start(&["docs"]).await;
            server.put_file("docs", "a.txt", b"a");
            let share = Arc::new(connected(&server).await);
            let hold = server.hold(HeldRequest::Rename, "a.txt", 0, at_side);
            let renaming = tokio::spawn({
                let share = Arc::clone(&share);
                async move {
                    share
                        .rename(&at("/Volumes/docs/a.txt"), &at("/Volumes/docs/b.txt"), false)
                        .await
                }
            });
            hold.reached().await;
            renaming.abort();
            let _ = renaming.await;
            assert_eq!(server.file("docs", "b.txt").is_some(), renamed);
        }
    }

    /// A client that drops a connection with an answer unread and a frame half sent is gone,
    /// and the server says so even when macOS never tells it (#2586, [`ask_if_still_there`]).
    /// Which hang-ups get lost is chance, so this makes 800; without the keepalive it goes red
    /// about every other time it runs alone, and nearly always beside a second copy.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_client_that_hangs_up_mid_frame_never_counts_as_connected() {
        let server = MemorySmbServer::start(&["docs"]).await;
        let port = server.port();
        for _ in 0..50 {
            let hang_ups: Vec<_> = (0..16).map(|_| tokio::spawn(hang_up_mid_frame(port))).collect();
            for hang_up in hang_ups {
                hang_up.await.expect("it connects, asks, and drops");
            }
        }
        assert_eq!(server.connections_opened(), 800);
        let closed = tokio::time::timeout(Duration::from_secs(5), server.all_connections_closed()).await;
        assert!(closed.is_ok(), "{} still count as open", server.open_connections());
    }

    /// Asks for one answer, leaves it unread, and drops the connection halfway into a WRITE's
    /// worth of bytes, as a switched-off copy does.
    async fn hang_up_mid_frame(port: u16) {
        use smb2::msg::header::Header;
        use smb2::pack::{Pack, WriteCursor};
        use std::io::Write;

        let mut echo = WriteCursor::new();
        Header::new_request(smb2::types::Command::Echo).pack(&mut echo);
        echo.write_u16_le(4);
        echo.write_u16_le(0);
        let echo = echo.into_inner();
        let mut bytes = u32::try_from(echo.len()).expect("short").to_be_bytes().to_vec();
        bytes.extend_from_slice(&echo);

        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.expect("connects");
        stream.write_all(&bytes).await.expect("asks");
        stream.readable().await.expect("the answer is there");
        // As much of one big frame as the socket takes, so the rest is still on its way at the
        // drop. That's what makes the hang-up one macOS can lose.
        let mut stream = stream.into_std().expect("still nonblocking");
        let _ = stream.write(&0x00ff_ffff_u32.to_be_bytes());
        let chunk = vec![0; 512 * 1024];
        for _ in 0..8 {
            if stream.write(&chunk).is_err() {
                break;
            }
        }
    }
}
