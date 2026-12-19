//! Linux: `SO_PEERCRED`'s pid, a pidfd (`SO_PEERPIDFD`, kernel 6.5+) so a reused pid can't stand
//! in for an exited peer, and `/proc/<pid>/exe`. No code signatures exist, so the level is
//! `CommandLine` at best, and nothing closes connect-fork-exec (there's no exec generation to
//! compare): the pin catches a peer that's gone or now runs a different executable
//! (`socket-peer-identity-windows-linux.md` § Linux).

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::PathBuf;
use std::sync::Arc;

use tauri::{AppHandle, Runtime};
use tokio_util::sync::CancellationToken;

use crate::mcp::socket::peer::{AgentLabel, IdentityLevel, PeerIdentity, PeerPin};

pub(crate) use super::unix::{Bound, bind, socket_file};

pub(crate) async fn serve<R: Runtime + 'static>(app: AppHandle<R>, bound: Bound, stop: CancellationToken) {
    super::unix::serve(app, bound, stop, identify).await;
}

/// Our own forwarder, by name: Linux can't prove it, so `cmdr`'s parent is taken as the agent.
fn named_like_cmdr(path: &std::path::Path) -> bool {
    let stem = path.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default();
    stem == "cmdr" || stem == "cmdr-cli"
}

/// `SO_PEERPIDFD` (`asm-generic/socket.h`), which `libc` doesn't export at the top level.
const SO_PEERPIDFD: libc::c_int = 77;

fn identify(stream: &tokio::net::UnixStream) -> Option<(PeerIdentity, Arc<dyn PeerPin>)> {
    let pid = stream.peer_cred().ok()?.pid()?;
    let pidfd = peer_pidfd(stream.as_raw_fd());
    let exe = exe_of(pid)?;
    let pin = Arc::new(ProcessPin {
        pid,
        pidfd,
        exe: exe.clone(),
    });
    if !pin.still_the_same() {
        return None;
    }
    let agent_path = match named_like_cmdr(&exe) {
        true => parent_of(pid).and_then(exe_of),
        false => Some(exe),
    };
    let identity = match agent_path {
        Some(path) => PeerIdentity {
            peer_is_cmdr: false,
            level: IdentityLevel::CommandLine,
            agent: AgentLabel {
                path: Some(path),
                identifier: None,
                signer: None,
            },
        },
        // `cmdr`'s parent is gone or unreadable (re-parented to init, say).
        None => PeerIdentity::unknown(),
    };
    Some((identity, pin))
}

struct ProcessPin {
    pid: libc::pid_t,
    pidfd: Option<OwnedFd>,
    exe: PathBuf,
}

impl PeerPin for ProcessPin {
    fn still_the_same(&self) -> bool {
        let alive = self.pidfd.as_ref().is_none_or(|pidfd| !has_exited(pidfd));
        alive && exe_of(self.pid).as_ref() == Some(&self.exe)
    }
}

fn peer_pidfd(socket: libc::c_int) -> Option<OwnedFd> {
    let mut fd: libc::c_int = -1;
    let mut len = libc::socklen_t::try_from(size_of::<libc::c_int>()).ok()?;
    // SAFETY: `fd` is writable for `len` bytes; `len` is a valid in/out pointer.
    let got = unsafe {
        libc::getsockopt(
            socket,
            libc::SOL_SOCKET,
            SO_PEERPIDFD,
            (&raw mut fd).cast(),
            &raw mut len,
        )
    };
    // SAFETY: on success the kernel handed us a new pidfd nothing else owns.
    (got == 0 && fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
}

/// A pidfd polls readable once its process has exited.
fn has_exited(pidfd: &OwnedFd) -> bool {
    let mut poll = libc::pollfd {
        fd: pidfd.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one valid `pollfd`, a zero timeout.
    let ready = unsafe { libc::poll(&raw mut poll, 1, 0) };
    ready != 0
}

fn exe_of(pid: libc::pid_t) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/exe")).ok()
}

/// The fourth field of `/proc/<pid>/stat`, read after the command name's closing paren (a name may
/// hold spaces and parens).
fn parent_of(pid: libc::pid_t) -> Option<libc::pid_t> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    parent_from_stat(&stat)
}

fn parent_from_stat(stat: &str) -> Option<libc::pid_t> {
    let after_name = &stat[stat.rfind(')')? + 1..];
    after_name.split_whitespace().nth(1)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_parent_is_read_past_a_name_with_spaces_and_parens() {
        assert_eq!(parent_from_stat("4242 (my (odd) name) S 17 4242 4242 0 -1"), Some(17));
        assert_eq!(parent_from_stat("garbage"), None);
    }

    #[tokio::test]
    async fn a_peer_in_this_process_is_pinned_and_labelled() {
        let (server, _client) = tokio::net::UnixStream::pair().expect("pair");
        let (identity, pin) = identify(&server).expect("the kernel names the peer");
        assert!(pin.still_the_same());
        assert_eq!(identity.level, IdentityLevel::CommandLine);
    }
}
