//! Which sockets apps have a file of a GVFS share open through.
//!
//! An app can talk to GVFS without its FUSE mount (GNOME Files, `gio`, anything opening an `smb://`
//! address), and then no open file of it is in `/proc`. What is there is a socket: for each file
//! an app opens, the share's own process (`gvfsd-smb`) makes a `socketpair`, keeps one end, and
//! hands the app the other, until the app closes the file (`daemon/gvfschannel.c`). An app that's
//! only connected has a D-Bus connection to that process instead, and the listening end of one has
//! an address. So ❗ **a pair with no address at either end is an open file**, and nothing else is
//! (gvfs 1.54.4: the evidence is in `volume_lifecycle/DETAILS.md` § "Eject").
//!
//! The kernel says which socket is the other end (`sock_diag(7)`), to any account, also when nobody
//! this account may look into holds it. Whatever can't be asked is `None`, ❌ never "no file is open",
//! and ❌ never a reason to keep a share mounted.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The inodes of the far ends of the socket pairs the share at `share_root` has files open through,
/// or `None` when that can't be asked. Blocks, for up to `bus_limit` while the session bus says
/// which process serves the share; ❌ never on the share's server.
pub(super) fn open_file_sockets(share_root: &Path, bus_limit: Duration) -> Option<HashSet<u32>> {
    if !share_root.to_str().is_some_and(crate::volumes::is_gvfs_share) {
        return Some(HashSet::new());
    }
    let asked = tauri::async_runtime::block_on(async {
        tokio::time::timeout(bus_limit, crate::volumes::gvfs_tracker::serving_process(share_root)).await
    });
    let found = match asked {
        // ❗ Its number means nothing in another PID namespace, where it can be anyone's.
        Ok(Ok(Some(daemon))) if is_gvfs_itself(daemon) => far_ends_of_unnamed_pairs(daemon),
        Ok(Ok(Some(daemon))) => Err(io::Error::other(format!("process {daemon} isn't GVFS's"))),
        Ok(Ok(None)) => Ok(HashSet::new()),
        Ok(Err(e)) => Err(io::Error::other(e)),
        Err(elapsed) => Err(elapsed.into()),
    };
    found
        .inspect_err(|e| log::debug!(target: "cmdr_lib::file_system::volume::eject::platform::imp::gvfs_clients", "Can't tell which files GVFS itself has open on the share: {e}"))
        .ok()
}

/// Which of `far_ends` still stand for an open file. One that can't be asked about doesn't.
pub(super) fn still_open(far_ends: impl IntoIterator<Item = u32>) -> HashSet<u32> {
    let Ok(kernel) = SocketDiagnostics::open() else {
        return HashSet::new();
    };
    far_ends
        .into_iter()
        .filter(|&far_end| matches!(kernel.other_end_of_pair(far_end), Ok(Some(_))))
        .collect()
}

/// Whether the FUSE mount on `device` still has to answer the kernel, as `gvfsd-fuse` does for each
/// closed file while the share's server is silent. An app that merely has a file open there asks
/// nothing. `false` when the kernel doesn't say.
pub(super) fn fuse_mount_awaits_an_answer(device: u64) -> bool {
    // The kernel names a connection by its mount's device, whose major number is 0. Only the account
    // that mounted it may read this, and it's text the kernel makes up, so nothing can hold it up.
    let waiting = format!("/sys/fs/fuse/connections/{}/waiting", libc::minor(device));
    fs::read_to_string(waiting).is_ok_and(|requests| counts_any(&requests))
}

/// Whether the text of a `waiting` file counts at least one request.
fn counts_any(requests: &str) -> bool {
    requests.trim().parse::<u64>().is_ok_and(|requests| requests > 0)
}

/// Whether `pid` is one of GVFS's own processes.
pub(super) fn is_gvfs_itself(pid: u32) -> bool {
    runs(pid, "gvfsd")
}

/// Whether `pid` is `gvfsd-fuse`, which opens a file here for each one that's open under the FUSE
/// mount, once however often it's open there, and none for itself.
pub(super) fn is_the_fuse_mount(pid: u32) -> bool {
    runs(pid, "gvfsd-fuse")
}

/// Whether the name of `pid`'s program starts with `name`.
fn runs(pid: u32, name: &str) -> bool {
    fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|exe| {
        exe.file_name().is_some_and(|program| {
            // NixOS runs `.gvfsd-fuse-wrapped`.
            program.to_string_lossy().trim_start_matches('.').starts_with(name)
        })
    })
}

/// The socket a `/proc/<pid>/fd` link names, by inode.
pub(super) fn socket_inode(target: &Path) -> Option<u32> {
    target
        .to_str()?
        .strip_prefix("socket:[")?
        .strip_suffix(']')?
        .parse()
        .ok()
}

/// The far ends of the socket pairs process `pid` holds one end of.
fn far_ends_of_unnamed_pairs(pid: u32) -> io::Result<HashSet<u32>> {
    let kernel = SocketDiagnostics::open()?;
    let mut far_ends = HashSet::new();
    let mut unanswered = None;
    for entry in cmdr_fs::dir_read::read_dir(PathBuf::from(format!("/proc/{pid}/fd")))?.flatten() {
        // Its stdio is whatever started the session's, which can be a socket pair too.
        if matches!(entry.file_name().to_str(), Some("0" | "1" | "2")) {
            continue;
        }
        let Some(inode) = fs::read_link(entry.path()).ok().and_then(|link| socket_inode(&link)) else {
            continue;
        };
        match kernel.other_end_of_pair(inode) {
            Ok(far_end) => far_ends.extend(far_end),
            Err(e) => unanswered = Some(e),
        }
    }
    match unanswered {
        // One socket without an answer mustn't hide the file another one stands for.
        Some(e) if far_ends.is_empty() => Err(e),
        _ => Ok(far_ends),
    }
}

/// The kernel's `sock_diag(7)`, asked about one unix socket at a time: its answer doesn't grow with
/// the number of sockets on the machine, as the whole list would.
struct SocketDiagnostics(OwnedFd);

/// From `linux/sock_diag.h` and `linux/unix_diag.h`, which `libc` doesn't carry.
const SOCK_DIAG_BY_FAMILY: u16 = 20;
const UDIAG_SHOW_NAME: u32 = 0x1;
const UDIAG_SHOW_PEER: u32 = 0x4;
const UNIX_DIAG_NAME: u16 = 0;
const UNIX_DIAG_PEER: u16 = 2;
/// The sizes of `nlmsghdr`, `unix_diag_req`, `unix_diag_msg`, and `rtattr`.
const HEADER_LEN: usize = 16;
const REQUEST_LEN: usize = 24;
const MESSAGE_LEN: usize = 16;
const ATTRIBUTE_LEN: usize = 4;

impl SocketDiagnostics {
    fn open() -> io::Result<Self> {
        // SAFETY: `socket` takes no pointers; its answer is checked below.
        let fd = unsafe {
            libc::socket(
                libc::AF_NETLINK,
                libc::SOCK_DGRAM | libc::SOCK_CLOEXEC,
                libc::NETLINK_SOCK_DIAG,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` is a descriptor `socket` just made, and nobody else has it.
        Ok(Self(unsafe { OwnedFd::from_raw_fd(fd) }))
    }

    /// The other end of the socket pair `inode` is one end of. `None` for any other socket, and
    /// once the other end is closed.
    fn other_end_of_pair(&self, inode: u32) -> io::Result<Option<u32>> {
        let Some(other_end) = self.unnamed_peer(inode)? else {
            return Ok(None);
        };
        // ❗ The other end too: a process's own connection to the session bus has no address
        // either, and the bus's end of it does.
        Ok((self.unnamed_peer(other_end)? == Some(inode)).then_some(other_end))
    }

    /// The other end of the unix socket `inode`, when the socket has no address. `None` for one
    /// that has, that isn't connected (anymore), or that isn't a unix socket.
    fn unnamed_peer(&self, inode: u32) -> io::Result<Option<u32>> {
        let request = request_for(inode);
        // SAFETY: the pointer and length are `request`'s own, which outlives the call.
        let sent = unsafe { libc::send(self.0.as_raw_fd(), request.as_ptr().cast(), request.len(), 0) };
        if sent < 0 {
            return Err(io::Error::last_os_error());
        }
        // Room for the longest address a unix socket can have, several times over.
        let mut answer = [0_u8; 1024];
        // The kernel answers inside `send`, so there's nothing to wait for.
        // SAFETY: the pointer and length are `answer`'s own, which outlives the call.
        let received = unsafe {
            libc::recv(
                self.0.as_raw_fd(),
                answer.as_mut_ptr().cast(),
                answer.len(),
                libc::MSG_DONTWAIT,
            )
        };
        match usize::try_from(received) {
            Ok(length) => Ok(unnamed_peer_in(&answer[..length])),
            Err(_) => Err(io::Error::last_os_error()),
        }
    }
}

/// `nlmsghdr` and `unix_diag_req` for the one socket `inode`.
fn request_for(inode: u32) -> Vec<u8> {
    let mut request = Vec::with_capacity(HEADER_LEN + REQUEST_LEN);
    request.extend(((HEADER_LEN + REQUEST_LEN) as u32).to_ne_bytes());
    request.extend(SOCK_DIAG_BY_FAMILY.to_ne_bytes());
    request.extend((libc::NLM_F_REQUEST as u16).to_ne_bytes());
    request.extend([0; 8]); // The sequence number and the port: one question at a time.
    request.extend([libc::AF_UNIX as u8, 0, 0, 0]);
    request.extend(u32::MAX.to_ne_bytes()); // In any state.
    request.extend(inode.to_ne_bytes());
    request.extend((UDIAG_SHOW_NAME | UDIAG_SHOW_PEER).to_ne_bytes());
    request.extend([0xff; 8]); // No cookie: whichever socket has the inode now.
    request
}

/// What [`SocketDiagnostics::unnamed_peer`] answers, from the kernel's reply. A socket it doesn't
/// know (not a unix one, or gone) comes back as another message type.
fn unnamed_peer_in(answer: &[u8]) -> Option<u32> {
    if answer.get(4..6)? != SOCK_DIAG_BY_FAMILY.to_ne_bytes() {
        return None;
    }
    let mut attributes = answer.get(HEADER_LEN + MESSAGE_LEN..)?;
    let mut peer = None;
    while attributes.len() >= ATTRIBUTE_LEN {
        let length = usize::from(u16::from_ne_bytes([attributes[0], attributes[1]]));
        let value = attributes.get(ATTRIBUTE_LEN..length)?;
        match u16::from_ne_bytes([attributes[2], attributes[3]]) {
            UNIX_DIAG_NAME => return None,
            UNIX_DIAG_PEER => peer = Some(u32::from_ne_bytes(value.try_into().ok()?)),
            _ => {}
        }
        attributes = attributes.get(length.next_multiple_of(4)..).unwrap_or_default();
    }
    // Zero once the other end is closed.
    peer.filter(|&peer| peer != 0)
}

#[cfg(test)]
#[path = "gvfs_clients_test.rs"]
mod tests;
