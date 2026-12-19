//! Unix, shared by the macOS and Linux arms: the socket file in its owner-only folder, and the
//! accept loop. Each arm brings its own way to identify a peer.

use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_cli::address::{fits_in_a_socket_address, socket_dir, socket_path};
use tauri::{AppHandle, Runtime};
use tokio::net::UnixStream;
use tokio_util::sync::CancellationToken;

use crate::mcp::socket::peer::{PeerIdentity, PeerPin};
use crate::mcp::socket::{SocketError, serve_connection};

/// How an arm reads who's on a connection: `None` when the kernel won't say, and the connection
/// is closed (fail closed).
pub(crate) type Identify = fn(&UnixStream) -> Option<(PeerIdentity, Arc<dyn PeerPin>)>;

pub(crate) struct Bound {
    listener: std::os::unix::net::UnixListener,
    path: PathBuf,
}

pub(crate) fn socket_file(bound: &Bound) -> Option<PathBuf> {
    Some(bound.path.clone())
}

/// Bind `<data_dir>/agent-socket/cmdr.sock`. The folder is made owner-only (and refused when
/// another user owns it), and the socket file 0600. Any socket file already there is stale: the
/// instance lock means no other Cmdr runs on this data dir.
pub(crate) fn bind(data_dir: &Path) -> Result<Bound, SocketError> {
    let path = socket_path(data_dir);
    if !fits_in_a_socket_address(&path) {
        return Err(SocketError::AddressTooLong);
    }
    let dir = socket_dir(data_dir);
    make_private_dir(&dir)?;
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.file_type().is_socket() => fs::remove_file(&path).map_err(SocketError::Io)?,
        Ok(_) => return Err(SocketError::Occupied),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(SocketError::Io(err)),
    }
    let listener = std::os::unix::net::UnixListener::bind(&path).map_err(SocketError::Io)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).map_err(SocketError::Io)?;
    listener.set_nonblocking(true).map_err(SocketError::Io)?;
    Ok(Bound { listener, path })
}

fn make_private_dir(dir: &Path) -> Result<(), SocketError> {
    match DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => return Ok(()),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
        Err(err) => return Err(SocketError::Io(err)),
    }
    let meta = fs::symlink_metadata(dir).map_err(SocketError::Io)?;
    // SAFETY: a plain call with no arguments.
    let me = unsafe { libc::geteuid() };
    if !meta.is_dir() || meta.uid() != me {
        return Err(SocketError::NotPrivate);
    }
    if meta.mode() & 0o077 != 0 {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(SocketError::Io)?;
    }
    Ok(())
}

/// Accept until stopped; each connection is identified, pinned, and served on its own task.
pub(crate) async fn serve<R: Runtime + 'static>(
    app: AppHandle<R>,
    bound: Bound,
    stop: CancellationToken,
    identify: Identify,
) {
    let listener = match tokio::net::UnixListener::from_std(bound.listener) {
        Ok(listener) => listener,
        Err(err) => {
            log::warn!(target: "mcp::socket", "MCP socket: couldn't start accepting: {err}");
            return;
        }
    };
    loop {
        let accepted = tokio::select! {
            accepted = listener.accept() => accepted,
            () = stop.cancelled() => return,
        };
        let stream = match accepted {
            Ok((stream, _)) => stream,
            Err(err) => {
                log::debug!(target: "mcp::socket", "MCP socket: an accept didn't complete: {err}");
                continue;
            }
        };
        let Some((identity, pin)) = identify(&stream) else {
            log::warn!(target: "mcp::socket", "MCP socket: the kernel couldn't say who connected, closing the connection");
            continue;
        };
        let app = app.clone();
        let stop = stop.clone();
        tauri::async_runtime::spawn(serve_connection(app, stream, identity, pin, stop));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn short_tempdir() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("cs")
            .tempdir_in("/tmp")
            .expect("tempdir")
    }

    #[test]
    fn the_folder_is_owner_only_and_the_socket_0600() {
        let data = short_tempdir();
        let bound = bind(data.path()).expect("bind");
        let dir_mode = fs::metadata(socket_dir(data.path())).expect("dir").mode() & 0o777;
        let sock_mode = fs::symlink_metadata(&bound.path).expect("socket").mode() & 0o777;
        assert_eq!(dir_mode, 0o700);
        assert_eq!(sock_mode, 0o600);
    }

    #[test]
    fn a_loose_folder_is_tightened_and_a_stale_socket_replaced() {
        let data = short_tempdir();
        let dir = socket_dir(data.path());
        fs::create_dir(&dir).expect("mkdir");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).expect("chmod");
        drop(bind(data.path()).expect("first bind"));
        let again = bind(data.path()).expect("a stale socket file doesn't block the next bind");
        assert_eq!(fs::metadata(&dir).expect("dir").mode() & 0o777, 0o700);
        assert!(std::os::unix::net::UnixStream::connect(&again.path).is_ok());
    }

    #[test]
    fn something_else_at_the_socket_path_is_left_alone() {
        let data = short_tempdir();
        fs::create_dir(socket_dir(data.path())).expect("mkdir");
        fs::write(socket_path(data.path()), b"not a socket").expect("write");
        assert!(matches!(bind(data.path()), Err(SocketError::Occupied)));
        assert_eq!(fs::read(socket_path(data.path())).expect("kept"), b"not a socket");
    }

    #[test]
    fn a_data_dir_too_deep_gets_no_socket() {
        let deep = PathBuf::from(format!("/tmp/{}", "d".repeat(120)));
        assert!(matches!(bind(&deep), Err(SocketError::AddressTooLong)));
        assert!(!deep.exists(), "nothing was created on the way");
    }
}
