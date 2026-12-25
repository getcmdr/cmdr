//! The named pipe between a new launch and the running Cmdr: the sender (`send`, plain
//! blocking I/O before the app is up) and the server (`serve`, on the async runtime).

use std::fs::{File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;

use tauri::{AppHandle, Wry};
use tokio::net::windows::named_pipe::ServerOptions;
use windows_sys::Win32::Foundation::ERROR_PIPE_BUSY;
use windows_sys::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;
use windows_sys::Win32::System::Pipes::{GetNamedPipeServerProcessId, WaitNamedPipeW};
use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

use super::super::handoff::{self, ACK_TIMEOUT, Sent};
use super::super::wire::Launch;
use super::{Arrival, dispatch};

/// How long a sender waits for a free pipe instance when the server is between two
/// connections. The server makes the next instance right after each connect.
const BUSY_WAIT_MS: u32 = 1_000;

/// Sends `launch` to the Cmdr listening on `name`. Logs nothing: it runs before the logger.
pub(super) fn send(name: &str, launch: &Launch) -> Sent {
    let Some(pipe) = connect(name) else {
        return Sent::Unanswered;
    };
    let_the_server_take_focus(&pipe);
    handoff::exchange(pipe, launch, ACK_TIMEOUT)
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
            tauri::async_runtime::spawn(async move {
                if let Some(launch) = handoff::take_launch(pipe, handoff::answering).await {
                    dispatch(&app, launch.request, Arrival::HandedOff);
                }
            });
        }
    });
}
