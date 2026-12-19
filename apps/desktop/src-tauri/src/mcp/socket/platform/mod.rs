//! What differs per OS for the agent socket: binding it owner-only, accepting, and reading who's on
//! the other end (`docs/guides/platform-seams.md`). macOS and Linux share the Unix socket in
//! `unix.rs` and differ in how they identify a peer; Windows is a named pipe.
//!
//! Every arm also provides `serve(app, bound, stop)`, the accept loop that identifies and pins each
//! peer and hands it to `super::serve_connection`. It's generic over the runtime and async, so no
//! `const` pin can name it; the arms' signatures match by hand.

use std::path::{Path, PathBuf};

use super::SocketError;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows/mod.rs")]
mod imp;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod signing;
#[cfg(unix)]
mod unix;

/// A bound, not yet accepting, socket or pipe.
pub(super) use imp::Bound;

const _: fn(&Path) -> Result<Bound, SocketError> = bind;
/// Bind the agent socket of the Cmdr on `data_dir`, owner-only.
pub(super) use imp::bind;

const _: fn(&Bound) -> Option<PathBuf> = socket_file;
/// The file to remove when the socket stops: the Unix socket's path; a pipe goes with its handles.
pub(super) use imp::socket_file;

/// Accept until `stop` fires; identify, pin, and serve each connection on its own task.
pub(super) use imp::serve;
