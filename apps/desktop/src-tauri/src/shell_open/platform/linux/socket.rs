//! The Unix socket between a new launch and the running Cmdr: the sender (`send`, plain blocking
//! I/O before the app is up) and the server (`serve`, on the async runtime).
//!
//! It sits in the data dir, beside the instance lock and per data dir like it, so a dev build, a
//! worktree build, and the installed app each answer only their own launches.

use std::fs::{self, File, Permissions};
use std::io;
use std::os::fd::AsRawFd as _;
use std::os::unix::fs::{FileTypeExt as _, PermissionsExt as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use tauri::{AppHandle, Wry};

use super::super::handoff::{self, ACK_TIMEOUT, Sent};
use super::super::wire::Launch;
use super::dispatch;

/// Beside `.instance.lock` and `.instance.pid` (`crate::instance_lock`).
const SOCKET_FILE_NAME: &str = ".instance.sock";

/// How long the server waits after a refused accept (out of file descriptors, say), so a lasting
/// one doesn't spin.
const ACCEPT_RETRY: Duration = Duration::from_millis(500);

/// The socket this process opened, for [`remove`].
static OPENED: OnceLock<PathBuf> = OnceLock::new();

/// Runs `act` on an address for the socket in `data_dir`.
///
/// ❗ Never on the plain path: a socket address holds 107 bytes, and a data dir can be deeper
/// (`CMDR_DATA_DIR`, a long home). Through an open folder's `/proc` entry it always fits.
fn at_address<T>(data_dir: &Path, act: impl FnOnce(&Path) -> io::Result<T>) -> io::Result<T> {
    let dir = File::open(data_dir)?;
    act(Path::new(&format!(
        "/proc/self/fd/{}/{SOCKET_FILE_NAME}",
        dir.as_raw_fd()
    )))
}

/// Sends `launch` to the Cmdr running on `data_dir`. Logs nothing: it runs before the logger. No
/// socket, or a stale one nobody listens on, reads as nobody there.
pub(super) fn send(data_dir: &Path, launch: &Launch) -> Sent {
    match at_address(data_dir, |address| UnixStream::connect(address)) {
        Ok(stream) => handoff::exchange(stream, launch, ACK_TIMEOUT),
        Err(_) => Sent::Unanswered,
    }
}

/// Opens the socket, for this user only. The instance lock is held by now, so a socket already
/// there is a crashed Cmdr's and makes way. Anything else by that name is left alone.
fn open(data_dir: &Path) -> io::Result<UnixListener> {
    let path = data_dir.join(SOCKET_FILE_NAME);
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.file_type().is_socket() => fs::remove_file(&path)?,
        Ok(_) => return Err(io::Error::from(io::ErrorKind::AlreadyExists)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    let listener = at_address(data_dir, |address| UnixListener::bind(address))?;
    // Until this lands, the umask decides who can connect; `is_ours` turns the others away.
    fs::set_permissions(&path, Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

/// Whether the process on the other end runs as this user. The file's mode says so already, except
/// in the moment before it's set; root passes a mode, and has no launch to hand over.
fn is_ours(stream: &tokio::net::UnixStream) -> bool {
    // SAFETY: a plain call with no arguments.
    let ours = unsafe { libc::geteuid() };
    stream.peer_cred().is_ok_and(|peer| peer.uid() == ours)
}

/// Listens in `data_dir` for the rest of the process, answering each launch in turn.
pub(super) fn serve(app: AppHandle<Wry>, data_dir: &Path) {
    let listener = match open(data_dir) {
        Ok(listener) => listener,
        Err(err) => {
            log::warn!(target: "shell_open", "Couldn't open the launch socket, so later launches won't reach this Cmdr: {err}");
            return;
        }
    };
    // Set once: startup runs once per process.
    let _ = OPENED.set(data_dir.join(SOCKET_FILE_NAME));
    tauri::async_runtime::spawn(async move {
        let listener = match tokio::net::UnixListener::from_std(listener) {
            Ok(listener) => listener,
            Err(err) => {
                log::warn!(target: "shell_open", "Couldn't listen on the launch socket: {err}");
                return;
            }
        };
        loop {
            let stream = match listener.accept().await {
                Ok((stream, _)) => stream,
                Err(err) => {
                    log::warn!(target: "shell_open", "Couldn't answer a launch: {err}");
                    tokio::time::sleep(ACCEPT_RETRY).await;
                    continue;
                }
            };
            if !is_ours(&stream) {
                log::warn!(target: "shell_open", "Turned away a launch from another user");
                continue;
            }
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                if let Some(launch) = handoff::take_launch(stream, handoff::answering).await {
                    dispatch(&app, launch);
                }
            });
        }
    });
}

/// Removes the socket this process opened, if it did.
pub(super) fn remove() {
    if let Some(path) = OPENED.get() {
        // Best-effort: a socket left behind reads as nobody there, and the next Cmdr replaces it.
        let _ = fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::request::ShellRequest;
    use super::*;
    use crate::test_support::TestDir;

    fn link() -> Launch {
        ShellRequest::Link {
            link: "cmdr://settings/a.b".to_string(),
        }
        .into()
    }

    /// Answers one launch the way `serve` does, and gives back what it took.
    async fn answer_one(listener: UnixListener) -> Option<Launch> {
        let listener = tokio::net::UnixListener::from_std(listener).expect("a listener");
        let (stream, _) = listener.accept().await.expect("a launch");
        assert!(is_ours(&stream));
        handoff::take_launch(stream, || true).await
    }

    async fn send_from_a_thread(data_dir: PathBuf) -> Sent {
        tokio::task::spawn_blocking(move || send(&data_dir, &link()))
            .await
            .expect("the sender doesn't panic")
    }

    #[tokio::test]
    async fn a_launch_reaches_the_running_cmdr() {
        let dir = TestDir::new("launch-socket");
        let listener = open(&dir).expect("the socket opens");
        let (sent, taken) = tokio::join!(send_from_a_thread(dir.to_path_buf()), answer_one(listener));
        assert_eq!((sent, taken), (Sent::Taken, Some(link())));
    }

    /// A socket address holds 107 bytes; this folder alone is over 200.
    #[tokio::test]
    async fn a_deep_data_dir_works_too() {
        let dir = TestDir::new("launch-socket-deep");
        let deep = dir.join("d".repeat(100)).join("e".repeat(100));
        fs::create_dir_all(&deep).expect("mkdir");
        let listener = open(&deep).expect("the socket opens");
        let (sent, taken) = tokio::join!(send_from_a_thread(deep), answer_one(listener));
        assert_eq!((sent, taken), (Sent::Taken, Some(link())));
    }

    #[test]
    fn nobody_answers_without_a_socket_or_on_a_stale_one() {
        let dir = TestDir::new("launch-socket-stale");
        assert_eq!(send(&dir, &link()), Sent::Unanswered);
        drop(open(&dir).expect("the socket opens"));
        assert!(dir.join(SOCKET_FILE_NAME).exists(), "a crash leaves the file");
        assert_eq!(send(&dir, &link()), Sent::Unanswered);
        open(&dir).expect("the next Cmdr replaces it");
    }

    #[test]
    fn only_this_user_can_reach_it() {
        let dir = TestDir::new("launch-socket-mode");
        let _listener = open(&dir).expect("the socket opens");
        let meta = fs::symlink_metadata(dir.join(SOCKET_FILE_NAME)).expect("the socket");
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn a_file_by_that_name_is_left_alone() {
        let dir = TestDir::new("launch-socket-file");
        let path = dir.join(SOCKET_FILE_NAME);
        fs::write(&path, b"not a socket").expect("write");
        assert_eq!(
            open(&dir).map(drop).map_err(|err| err.kind()),
            Err(io::ErrorKind::AlreadyExists)
        );
        assert_eq!(fs::read(&path).expect("kept"), b"not a socket");
    }
}
