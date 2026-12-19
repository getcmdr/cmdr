//! Windows: a named pipe per data dir (`cmdr_cli::address::pipe_name`), owner-only, local only,
//! and refusing to start when someone already holds the name (`first_pipe_instance`): a pipe name
//! is machine-wide, so another user could squat it. `cmdr` checks the other way round too (the
//! server must run as its user).

use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr;

use cmdr_cli::address::pipe_name;
use tauri::{AppHandle, Runtime};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use tokio_util::sync::CancellationToken;
use windows_sys::Win32::Foundation::{HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use super::peer;
use crate::mcp::socket::{SocketError, serve_connection};

pub(crate) struct Bound {
    first: NamedPipeServer,
    name: String,
}

/// A pipe leaves nothing behind to remove.
pub(crate) fn socket_file(_bound: &Bound) -> Option<std::path::PathBuf> {
    None
}

pub(crate) fn bind(data_dir: &Path) -> Result<Bound, SocketError> {
    let name = pipe_name(data_dir);
    let first = create(&name, true).map_err(|err| match err.kind() {
        io::ErrorKind::PermissionDenied => SocketError::Occupied,
        _ => SocketError::Io(err),
    })?;
    Ok(Bound { first, name })
}

/// One pipe instance with an owner-only DACL (`D:P(A;;GA;;;<me>)`), remote clients refused.
fn create(name: &str, first: bool) -> io::Result<NamedPipeServer> {
    let me = current_user_sid()?;
    let sddl: Vec<u16> = OsStr::new(&format!("D:P(A;;GA;;;{me})"))
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
    // SAFETY: `sddl` is NUL-terminated UTF-16 and outlives the call; `descriptor` is a valid out
    // pointer; the size out pointer may be null.
    let converted = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &raw mut descriptor,
            ptr::null_mut(),
        )
    };
    if converted == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut attributes = SECURITY_ATTRIBUTES {
        nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).unwrap_or(0),
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    let mut options = ServerOptions::new();
    options.first_pipe_instance(first).reject_remote_clients(true);
    // SAFETY: `attributes` points at a descriptor that stays alive until after the call returns.
    let created = unsafe { options.create_with_security_attributes_raw(name, (&raw mut attributes).cast()) };
    // SAFETY: `descriptor` was allocated by the conversion above with `LocalAlloc`.
    unsafe { LocalFree(descriptor) };
    created
}

fn current_user_sid() -> io::Result<String> {
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: the current-process pseudo-handle and a valid out pointer.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `token` was opened above; it's closed when this drops.
    let token =
        unsafe { <std::os::windows::io::OwnedHandle as std::os::windows::io::FromRawHandle>::from_raw_handle(token) };
    let raw = std::os::windows::io::AsRawHandle::as_raw_handle(&token) as HANDLE;
    let mut needed = 0u32;
    // SAFETY: a size query with a null buffer.
    unsafe { GetTokenInformation(raw, TokenUser, ptr::null_mut(), 0, &raw mut needed) };
    let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
    // SAFETY: `buffer` is writable for at least `needed` bytes and aligned for `TOKEN_USER`.
    if unsafe { GetTokenInformation(raw, TokenUser, buffer.as_mut_ptr().cast(), needed, &raw mut needed) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call above filled `buffer` with a `TOKEN_USER`.
    let sid = unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    let mut text: windows_sys::core::PWSTR = ptr::null_mut();
    // SAFETY: `sid` is valid inside `buffer`; `text` is a valid out pointer.
    if unsafe { ConvertSidToStringSidW(sid, &raw mut text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `text` is a NUL-terminated UTF-16 string the conversion allocated.
    let length = (0..).take_while(|&i| unsafe { *text.add(i) } != 0).count();
    // SAFETY: `text` holds `length` UTF-16 units before its NUL.
    let sid = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, length) });
    // SAFETY: allocated by `ConvertSidToStringSidW` with `LocalAlloc`.
    unsafe { LocalFree(text.cast()) };
    Ok(sid)
}

/// Accept until stopped: wait on the current instance, open the next one, serve the connected one.
pub(crate) async fn serve<R: Runtime + 'static>(app: AppHandle<R>, bound: Bound, stop: CancellationToken) {
    let Bound { mut first, name } = bound;
    loop {
        let connected = tokio::select! {
            connected = first.connect() => connected,
            () = stop.cancelled() => return,
        };
        let next = match create(&name, false) {
            Ok(next) => next,
            Err(err) => {
                log::warn!(target: "mcp::socket", "MCP socket: couldn't open the next pipe instance, so no more agents can connect: {err}");
                return;
            }
        };
        let pipe = std::mem::replace(&mut first, next);
        if let Err(err) = connected {
            log::debug!(target: "mcp::socket", "MCP socket: a client left before it connected: {err}");
            continue;
        }
        let Some((identity, pin)) = peer::identify(&pipe) else {
            log::warn!(target: "mcp::socket", "MCP socket: couldn't tell who connected, closing the connection");
            continue;
        };
        let app = app.clone();
        let stop = stop.clone();
        tauri::async_runtime::spawn(serve_connection(app, pipe, identity, pin, stop));
    }
}
