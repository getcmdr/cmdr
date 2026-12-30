//! What differs per OS for the `cmdr` command: the byte pump to the agent socket, starting Cmdr,
//! the `cmdr <path>` hand-off, and where the OS keeps app data. One arm per OS
//! (`docs/guides/platform-seams.md`); Unix's socket pump is shared in `unix.rs`.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::locate::Place;
use crate::reach::Unreachable;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;
#[cfg(unix)]
mod unix;

/// Why a connect didn't produce a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConnectError {
    /// Nobody listens: no socket file, a stale one (refused), or no pipe.
    NotListening,
    /// The address is past the OS's limit: `sun_path` for a socket, 256 characters for a pipe.
    AddressTooLong,
    /// Whoever holds the address isn't this user: the socket folder is someone else's, or the
    /// pipe's server runs as another user (a pipe name is machine-wide).
    NotOurs,
    /// The OS refused this process the address (`EPERM` or `EACCES`, access denied on a pipe), as a
    /// sandbox around a shell does.
    Blocked,
    /// Anything else, like a file that isn't a socket.
    Other,
}

/// An open connection to the agent socket.
pub(crate) use imp::Connection;

const _: fn(&Path) -> Result<Connection, ConnectError> = connect;
/// Connect to the agent socket of the Cmdr on `data_dir`.
pub(crate) use imp::connect;

const _: fn(&Path) -> String = address;
/// What [`connect`] opens for `data_dir`, as a person would name it in a sandbox's settings.
pub(crate) use imp::address;

const _: fn(Connection) -> io::Result<()> = run;
/// Copy stdin to the connection and the connection to stdout until either side closes.
pub(crate) use imp::run;

const _: fn(&Place) -> Result<(), Unreachable> = start;
/// Start Cmdr with no window (`cmdr_cli::launch_mode::BACKGROUND_ARG`), without waiting for it.
pub(crate) use imp::start;

const _: fn(&Place) -> bool = already_running;
/// Whether this place's Cmdr is running already, so a missing socket means the setting is off.
pub(crate) use imp::already_running;

const _: fn(&[OsString]) -> ExitCode = delegate;
/// Everything but `cmdr mcp`: hand the arguments to the bundle's `cmdr <path>` script.
pub(crate) use imp::delegate;

const _: fn() -> Option<PathBuf> = os_data_dir;
/// The OS folder Tauri's `app_data_dir()` builds on (`dirs::data_dir()`).
pub(crate) use imp::os_data_dir;
