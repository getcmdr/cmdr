//! Unix, shared by the macOS and Linux arms: a `UnixStream` and two threads. No async runtime, so
//! `cmdr mcp` is a process start, a `connect`, and two `read` loops.

use std::io::{self, ErrorKind, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::Path;

use cmdr_cli::address::{fits_in_a_socket_address, socket_dir, socket_path};

use super::ConnectError;

pub(crate) type Connection = UnixStream;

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
        Err(err) if err.kind() == ErrorKind::NotFound => return Err(ConnectError::NotListening),
        Err(_) => return Err(ConnectError::Other),
    }
    UnixStream::connect(&path).map_err(|err| match err.kind() {
        ErrorKind::NotFound | ErrorKind::ConnectionRefused => ConnectError::NotListening,
        _ => ConnectError::Other,
    })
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
