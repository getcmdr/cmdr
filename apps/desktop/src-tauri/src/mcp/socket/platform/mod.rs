//! What differs per OS for the agent socket: binding it owner-only, accepting, and reading who's on
//! the other end (`docs/guides/platform-seams.md`). macOS and Linux share the Unix socket in
//! `unix.rs` and differ in how they identify a peer; Windows is a named pipe.
//!
//! Every arm also provides `serve(app, bound, stop)`, the accept loop that identifies and pins each
//! peer and hands it to `super::serve_connection`. It's generic over the runtime and async, so no
//! `const` pin can name it; the arms' signatures match by hand.

use std::path::{Path, PathBuf};

#[cfg(target_os = "macos")]
mod dev_sibling;
#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows/mod.rs")]
mod imp;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod signing;
#[cfg(unix)]
mod unix;

/// Why the socket didn't come up. Logged; the HTTP door's outcome type stays its own.
#[derive(Debug, thiserror::Error)]
pub enum SocketError {
    /// A Unix socket address holds about 100 bytes; a pipe is named by a short hash.
    #[cfg(unix)]
    #[error("the data folder is too deep for a socket address")]
    AddressTooLong,
    /// A pipe has no folder: its DACL is what keeps it private.
    #[cfg(unix)]
    #[error("the socket folder isn't a folder this user owns")]
    NotPrivate,
    #[error("something other than Cmdr's socket is at its address")]
    Occupied,
    #[error("{0}")]
    Io(std::io::Error),
}

/// A bound, not yet accepting, socket or pipe.
pub(super) use imp::Bound;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn(&Path) -> Result<Bound, SocketError> = bind;
    let _: fn(&Bound) -> Option<PathBuf> = socket_file;
}

/// Bind the agent socket of the Cmdr on `data_dir`, owner-only.
pub(super) use imp::bind;

/// The file to remove when the socket stops: the Unix socket's path; a pipe goes with its handles.
pub(super) use imp::socket_file;

/// Accept until `stop` fires; identify, pin, and serve each connection on its own task.
pub(super) use imp::serve;
