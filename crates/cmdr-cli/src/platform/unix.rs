//! Unix, shared by the macOS and Linux arms: a `UnixStream` and two threads. No async runtime, so
//! `cmdr mcp` is a process start, a `connect`, and two `read` loops.

use std::io::{self, ErrorKind, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::Path;

use cmdr_cli::address::{fits_in_a_socket_address, socket_dir, socket_path};

use super::{ConnectError, Start};
use crate::shell_path::has_a_scheme;

pub(crate) type Connection = UnixStream;

pub(crate) const SEPARATORS: &[char] = &['/'];
pub(crate) const SEPARATOR: &str = "/";
pub(crate) const SCOPE_ESCAPES: &[char] = &['\\'];

/// `C:\x` and `~x` are names like any other here.
pub(crate) fn start_of(typed: &str) -> Start {
    if typed.starts_with('/') {
        Start::Whole
    } else if typed == "~" || typed.starts_with("~/") || has_a_scheme(typed) {
        Start::HomeOrScheme
    } else {
        Start::Here
    }
}

pub(crate) fn escaped_for_a_scope(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for c in path.chars() {
        if matches!(c, '\\' | ',' | '"' | '\'') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The socket's folder must be this user's (the app makes it `0700`); one owned by anyone else
/// isn't Cmdr's, whoever answers in it.
pub(crate) fn connect(data_dir: &Path) -> Result<Connection, ConnectError> {
    let path = socket_path(data_dir);
    if !fits_in_a_socket_address(&path) {
        return Err(ConnectError::AddressTooLong);
    }
    match std::fs::symlink_metadata(socket_dir(data_dir)) {
        // SAFETY: a plain call with no arguments.
        Ok(meta) if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } => return Err(ConnectError::NotOurs),
        Ok(_) => {}
        Err(err) => return Err(why_not(&err)),
    }
    UnixStream::connect(&path).map_err(|err| why_not(&err))
}

/// What the OS's answer to a look at the folder, or to a `connect`, says about the socket.
fn why_not(err: &io::Error) -> ConnectError {
    match err.kind() {
        ErrorKind::NotFound | ErrorKind::ConnectionRefused => ConnectError::NotListening,
        // `EPERM` and `EACCES`: macOS's sandbox says the first, a mode or Landlock the second.
        ErrorKind::PermissionDenied => ConnectError::Blocked,
        _ => ConnectError::Other,
    }
}

pub(crate) fn address(data_dir: &Path) -> String {
    socket_path(data_dir).display().to_string()
}

/// Holds SIGINT back on every thread and hands it to one that waits for it, so `told` runs as plain code
/// rather than in a signal handler. ❗ Threads take the mask of the one that starts them, so this comes
/// before any other.
pub(crate) fn on_ctrl_c(told: Box<dyn Fn() + Send>) {
    if is_ignored(libc::SIGINT) {
        return;
    }
    let held = only(libc::SIGINT);
    // SAFETY: `held` is an initialized set that outlives the call, and no old mask is asked for.
    if unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, &raw const held, std::ptr::null_mut()) } != 0 {
        return;
    }
    std::thread::spawn(move || {
        loop {
            let mut came = 0;
            // SAFETY: both point at live values of this thread's own.
            if unsafe { libc::sigwait(&raw const held, &raw mut came) } == 0 {
                told();
            }
        }
    });
}

/// ❗ By the signal itself, not with a 130 of our own: a shell stops the script or the loop around a command
/// only when the signal is what ended it (`cmdr move a b; rm -r c` in a script).
pub(crate) fn end_as_ctrl_c_does() -> ! {
    let held = only(libc::SIGINT);
    // SAFETY: plain calls over an initialized set. The default action of SIGINT ends the process.
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_DFL);
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &raw const held, std::ptr::null_mut());
        libc::raise(libc::SIGINT);
    }
    std::process::exit(130)
}

fn is_ignored(signal: libc::c_int) -> bool {
    // SAFETY: a zeroed `sigaction` is a valid value to be written over, and no new action is set.
    unsafe {
        let mut now: libc::sigaction = std::mem::zeroed();
        libc::sigaction(signal, std::ptr::null(), &raw mut now) == 0 && now.sa_sigaction == libc::SIG_IGN
    }
}

fn only(signal: libc::c_int) -> libc::sigset_t {
    // SAFETY: `sigemptyset` initializes the set before anything reads it.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&raw mut set);
        libc::sigaddset(&raw mut set, signal);
        set
    }
}

/// Pump until Cmdr closes its end. Stdin's EOF half-closes the socket, so Cmdr finishes what's in
/// flight, answers it, and closes; this returns then, while the stdin thread may still sit in a
/// `read` the process exit ends.
pub(crate) fn run(socket: Connection) -> io::Result<()> {
    let mut to_cmdr = socket.try_clone()?;
    std::thread::spawn(move || {
        let _ = io::copy(&mut io::stdin().lock(), &mut to_cmdr);
        let _ = to_cmdr.shutdown(Shutdown::Write);
    });
    copy_flushing(socket, io::stdout().lock())
}

/// `io::copy`, but flushing each chunk: stdout is line-buffered, and a reply must reach the agent
/// the moment Cmdr sends it.
fn copy_flushing(mut from: impl Read, mut to: impl Write) -> io::Result<()> {
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = match from.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(read) => read,
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        to.write_all(&buffer[..read])?;
        to.flush()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;

    #[test]
    fn no_socket_and_a_stale_socket_both_read_as_nobody_listening() {
        let dir = short_tempdir();
        assert_eq!(connect(dir.path()).err(), Some(ConnectError::NotListening));

        let path = socket_path(dir.path());
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        assert_eq!(connect(dir.path()).err(), Some(ConnectError::NotListening));
        drop(UnixListener::bind(&path).expect("bind"));
        assert!(path.exists(), "a dropped listener leaves its file behind");
        assert_eq!(connect(dir.path()).err(), Some(ConnectError::NotListening));
    }

    #[test]
    fn a_live_socket_connects() {
        let dir = short_tempdir();
        let path = socket_path(dir.path());
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::set_permissions(path.parent().expect("parent"), std::fs::Permissions::from_mode(0o700))
            .expect("chmod");
        let _listener = UnixListener::bind(&path).expect("bind");
        assert!(connect(dir.path()).is_ok());
    }

    #[test]
    fn a_socket_folder_that_isnt_a_folder_isnt_ours() {
        let dir = short_tempdir();
        std::fs::write(socket_dir(dir.path()), b"").expect("a file where the folder goes");
        assert_eq!(connect(dir.path()).err(), Some(ConnectError::NotOurs));
    }

    #[test]
    fn a_refusal_by_the_os_is_blocked_and_nothing_else_is() {
        for (code, expected) in [
            (libc::EPERM, ConnectError::Blocked),
            (libc::EACCES, ConnectError::Blocked),
            (libc::ENOENT, ConnectError::NotListening),
            (libc::ECONNREFUSED, ConnectError::NotListening),
            (libc::ENOTSOCK, ConnectError::Other),
        ] {
            assert_eq!(why_not(&io::Error::from_raw_os_error(code)), expected, "errno {code}");
        }
    }

    /// Somebody listens, and this process may not get to it.
    #[test]
    fn a_socket_the_os_keeps_from_us_is_blocked() {
        // SAFETY: a plain call with no arguments.
        if unsafe { libc::geteuid() } == 0 {
            return; // Modes don't hold root back.
        }
        let dir = short_tempdir();
        let folder = socket_dir(dir.path());
        std::fs::create_dir_all(&folder).expect("mkdir");
        let _listener = UnixListener::bind(socket_path(dir.path())).expect("bind");
        let set_mode = |mode| std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode)).expect("chmod");
        set_mode(0o000);
        let answer = connect(dir.path()).err();
        // Before the assert, so the folder can go either way.
        set_mode(0o700);
        assert_eq!(answer, Some(ConnectError::Blocked));
    }

    #[test]
    fn a_data_dir_too_deep_for_a_socket_is_its_own_answer() {
        let deep = format!("/tmp/{}", "d".repeat(120));
        assert_eq!(connect(Path::new(&deep)).err(), Some(ConnectError::AddressTooLong));
    }

    #[test]
    fn every_chunk_reaches_the_writer_whole() {
        let mut out = Vec::new();
        copy_flushing(&b"{\"jsonrpc\":\"2.0\"}\n{\"id\":1}"[..], &mut out).expect("copy");
        assert_eq!(out, b"{\"jsonrpc\":\"2.0\"}\n{\"id\":1}");
    }

    /// macOS's `$TMPDIR` is deep enough that a socket inside it can overflow `sun_path`.
    fn short_tempdir() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("cc")
            .tempdir_in("/tmp")
            .expect("tempdir")
    }
}
