//! Which sockets apps have a file of a GVFS share open through.
//!
//! An app can talk to GVFS without its FUSE mount (GNOME Files, `gio`, anything opening an `smb://`
//! address), and then no open file of it is in `/proc`. What is there is a socket: for each file
//! an app opens, the share's own process (`gvfsd-smb`) makes a `socketpair`, keeps one end, and
//! hands the app the other, until the app closes the file (`daemon/gvfschannel.c`). An app that's
//! only connected has a D-Bus connection to that process instead, and the listening end of one has
//! an address. So ❗ **a pair with no address at either end is an open file**, and nothing else is
//! (gvfs 1.54.4: the evidence is in `volume/DETAILS.md` § "Eject").
//!
//! The kernel says which socket is the other end (`sock_diag(7)`), to any account. Whatever can't
//! be found out leaves the set empty: ❌ never a share that can't be unmounted over a guess.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long the session bus gets to say which process serves the share. It answers from memory, so
/// only a frozen `gvfsd` reaches this.
const BUS_LIMIT: Duration = Duration::from_secs(1);

/// The inodes of the sockets apps have files of the share at `share_root` open through, their own
/// ends. Blocks, for up to [`BUS_LIMIT`]; ❌ never on the share's server.
pub(super) fn open_file_sockets(share_root: &Path) -> HashSet<u32> {
    if !share_root.to_str().is_some_and(crate::volumes::is_gvfs_share) {
        return HashSet::new();
    }
    let asked = tauri::async_runtime::block_on(async {
        tokio::time::timeout(BUS_LIMIT, crate::volumes::gvfs_tracker::serving_process(share_root)).await
    });
    let found = match asked {
        Ok(Ok(Some(daemon))) => far_ends_of_unnamed_pairs(daemon),
        Ok(Ok(None)) => Ok(HashSet::new()),
        Ok(Err(e)) => Err(io::Error::other(e)),
        Err(elapsed) => Err(elapsed.into()),
    };
    found.unwrap_or_else(|e| {
        log::debug!("Can't tell which apps use the share through GVFS itself: {e}");
        HashSet::new()
    })
}

/// Whether `pid` is one of GVFS's own processes. `gvfsd-fuse` opens a file here for each one an app
/// opens under the FUSE mount, where the app itself is already seen, and keeps none of its own.
pub(super) fn is_gvfs_itself(pid: u32) -> bool {
    fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|exe| {
        exe.file_name().is_some_and(|name| {
            // NixOS runs `.gvfsd-fuse-wrapped`.
            name.to_string_lossy().trim_start_matches('.').starts_with("gvfsd")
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
    for entry in cmdr_fs::dir_read::read_dir(PathBuf::from(format!("/proc/{pid}/fd")))?.flatten() {
        // Its stdio is whatever started the session's, which can be a socket pair too.
        if matches!(entry.file_name().to_str(), Some("0" | "1" | "2")) {
            continue;
        }
        let Some(inode) = fs::read_link(entry.path()).ok().and_then(|link| socket_inode(&link)) else {
            continue;
        };
        let far_end = kernel.unnamed_peer(inode)?;
        // ❗ The far end too: this process's own connection to the session bus has no address
        // either, and the bus's end of it does.
        if let Some(far_end) = far_end
            && kernel.unnamed_peer(far_end)? == Some(inode)
        {
            far_ends.insert(far_end);
        }
    }
    Ok(far_ends)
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
