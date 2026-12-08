//! The named pipe between a new launch and the running Cmdr: the sender (`send`, plain
//! blocking I/O before the app is up) and the server (`serve`, on the async runtime).

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::time::Duration;

use tauri::{AppHandle, Wry};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use windows_sys::Win32::Foundation::ERROR_PIPE_BUSY;
use windows_sys::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;
use windows_sys::Win32::System::Pipes::{GetNamedPipeServerProcessId, WaitNamedPipeW};
use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

use super::request::ShellRequest;
use super::wire::{self, WireRefusal};
use super::{Arrival, answering, dispatch};

/// How long a sender waits for a free pipe instance when the server is between two
/// connections. The server makes the next instance right after each connect.
const BUSY_WAIT_MS: u32 = 1_000;

/// How long a sender waits for the server's ack before starting as a Cmdr of its own (and
/// meeting the instance lock).
const ACK_TIMEOUT: Duration = Duration::from_secs(3);

/// How long the server gives a connected sender to deliver its message.
const READ_TIMEOUT: Duration = Duration::from_secs(2);

/// Sends `request` to the Cmdr listening on `name`. `true` once it acked; `false` when nobody
/// listens, the pipe broke, or no ack came in time. Logs nothing: it runs before the logger.
pub(super) fn send(name: &str, request: &ShellRequest) -> bool {
    let Some(mut pipe) = connect(name) else {
        return false;
    };
    let_the_server_take_focus(&pipe);
    if pipe.write_all(&wire::frame(request)).is_err() {
        return false;
    }
    // A blocking read has no timeout of its own, and a server that never answers must not
    // hold this launch: the read runs on a thread the timeout can walk away from.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut ack = [0u8; 1];
        // Best-effort: a receiver that timed out has stopped listening.
        let _ = tx.send(pipe.read_exact(&mut ack).ok().map(|()| ack[0]));
    });
    wire::is_ack(rx.recv_timeout(ACK_TIMEOUT).ok().flatten())
}

/// Opens the client end, waiting out a busy server once. `None` when there's no pipe at all
/// (no Cmdr runs on this data dir), the usual answer.
fn connect(name: &str) -> Option<File> {
    let open = || {
        OpenOptions::new()
            .read(true)
            .write(true)
            // ❗ Identification only: a server that isn't ours can't act as this user.
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(name)
    };
    match open() {
        Ok(pipe) => Some(pipe),
        Err(err) if err.raw_os_error() == i32::try_from(ERROR_PIPE_BUSY).ok() => {
            let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            // SAFETY: `wide` is a live NUL-terminated name for the call.
            let freed = unsafe { WaitNamedPipeW(wide.as_ptr(), BUSY_WAIT_MS) } != 0;
            freed.then(open).and_then(Result::ok)
        }
        Err(_) => None,
    }
}

/// Lets the running Cmdr bring its window forward. Windows lets only the process the person
/// just used (this one, started from Explorer or the taskbar) take the foreground, so it passes
/// that right on; without it the raise only flashes the taskbar button.
fn let_the_server_take_focus(pipe: &File) {
    let mut server_pid = 0u32;
    // SAFETY: `pipe` is a live client handle to a named pipe; `server_pid` is a writable `u32`.
    let known = unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &raw mut server_pid) } != 0;
    if known {
        // SAFETY: plain call on a process id; a refusal only leaves the raise to flash.
        unsafe { AllowSetForegroundWindow(server_pid) };
    }
}

/// Listens on `name` for the rest of the process, answering each launch in turn.
pub(super) fn serve(app: AppHandle<Wry>, name: String) {
    tauri::async_runtime::spawn(async move {
        // `first_pipe_instance`: if a pipe by this name already exists, it isn't ours, and
        // answering beside it would split the launches.
        let mut server = match ServerOptions::new()
            .first_pipe_instance(true)
            .reject_remote_clients(true)
            .create(&name)
        {
            Ok(server) => server,
            Err(err) => {
                log::warn!(target: "shell_open", "Couldn't open the launch pipe, so later launches won't reach this Cmdr: {err}");
                return;
            }
        };
        loop {
            let connected = server.connect().await;
            let next = match ServerOptions::new().reject_remote_clients(true).create(&name) {
                Ok(next) => next,
                Err(err) => {
                    log::warn!(target: "shell_open", "Couldn't reopen the launch pipe; later launches won't reach this Cmdr: {err}");
                    return;
                }
            };
            let pipe = std::mem::replace(&mut server, next);
            if let Err(err) = connected {
                log::debug!(target: "shell_open", "A launch left before it was answered: {err}");
                continue;
            }
            let app = app.clone();
            tauri::async_runtime::spawn(async move { answer(&app, pipe).await });
        }
    });
}

/// Why a connected launch's message wasn't taken.
#[derive(Debug, thiserror::Error)]
enum ReadFailure {
    #[error("the pipe broke: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Refused(#[from] WireRefusal),
}

async fn read_request(pipe: &mut NamedPipeServer) -> Result<ShellRequest, ReadFailure> {
    let mut header = [0u8; 4];
    pipe.read_exact(&mut header).await?;
    let mut body = vec![0u8; wire::body_len(header)?];
    pipe.read_exact(&mut body).await?;
    Ok(wire::decode(&body)?)
}

/// Reads one launch's request, acks it, and acts on it. Past exit (`answering`), it's dropped
/// unacked, so the launch starts as the next Cmdr.
async fn answer(app: &AppHandle<Wry>, mut pipe: NamedPipeServer) {
    let request = match tokio::time::timeout(READ_TIMEOUT, read_request(&mut pipe)).await {
        Ok(Ok(request)) => request,
        Ok(Err(failure)) => {
            log::warn!(target: "shell_open", "Dropped a launch's message: {failure}");
            return;
        }
        Err(_) => {
            log::warn!(target: "shell_open", "Dropped a launch that sent nothing in time");
            return;
        }
    };
    if !answering() {
        return;
    }
    if let Err(err) = pipe.write_all(&[wire::ACK]).await {
        // The launch may still be waiting, or gone: either way it acts on its own (a new Cmdr
        // meets the instance lock), so this one doesn't act twice.
        log::warn!(target: "shell_open", "Couldn't ack a launch, leaving it to start on its own: {err}");
        return;
    }
    dispatch(app, request, Arrival::HandedOff);
}
