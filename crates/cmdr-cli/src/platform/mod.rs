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

/// What a path someone typed starts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Start {
    /// A root, so it's whole.
    Whole,
    /// `~` or `~/…`, or a scheme (`mtp://…`), which Cmdr reads itself.
    HomeOrScheme,
    /// The shell's folder.
    Here,
    /// A place only the shell knows, like the current folder of another drive (`C:notes`).
    Unclear,
}

const _: fn(&str) -> Start = start_of;
/// What `typed` starts from, as this OS reads a path.
pub(crate) use imp::start_of;

const _: &[char] = SEPARATORS;
/// The characters that end a name in a path.
pub(crate) use imp::SEPARATORS;

const _: &str = SEPARATOR;
/// The one to put between a folder and a name.
pub(crate) use imp::SEPARATOR;

const _: &[char] = SCOPE_ESCAPES;
/// The characters that make the next one plain in a search's scope.
pub(crate) use imp::SCOPE_ESCAPES;

const _: fn(&str) -> String = escaped_for_a_scope;
/// A path spelled so a search's scope reads it back as one folder (`escape_scope_value` in
/// `cmdr-search`).
pub(crate) use imp::escaped_for_a_scope;

fn _talks<C: io::Read + io::Write + Send + 'static>() {}
const _: fn() = _talks::<Connection>;
const _: fn(&Connection) -> io::Result<Connection> = Connection::try_clone;
/// An open connection to the agent socket. A clone is the same connection, so one thread can read while
/// another writes.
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

const _: fn(Box<dyn Fn() + Send>) = on_ctrl_c;
/// Runs this at each Ctrl-C from now on, on a thread of its own, where the process would end. Nothing
/// changes for a process that was started to ignore Ctrl-C (`nohup`, a script's `&`).
pub(crate) use imp::on_ctrl_c;

const _: fn() -> ! = end_as_ctrl_c_does;
/// Ends the process the way Ctrl-C does with nobody listening, which a shell reads as 130.
pub(crate) use imp::end_as_ctrl_c_does;

const _: fn(&[OsString], bool) -> ExitCode = delegate;
/// Everything but `cmdr mcp` and the verbs: hand the arguments to the bundle's `cmdr <path>` script, with
/// whether verbs run here (`verb_switch`).
pub(crate) use imp::delegate;

const _: fn() -> Option<PathBuf> = os_data_dir;
/// The OS folder Tauri's `app_data_dir()` builds on (`dirs::data_dir()`).
pub(crate) use imp::os_data_dir;
