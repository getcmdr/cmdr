//! Windows: a named pipe on a current-thread runtime. A synchronous pipe handle serializes a
//! blocked read against a write on the same file object, so the pump needs overlapped I/O.
//!
//! A pipe name is machine-wide, so another user could create Cmdr's first and collect what an
//! agent sends. [`connect`] therefore checks that the pipe's server runs as this user.

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use cmdr_cli::address::pipe_name;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
use tokio::runtime::{Builder, Runtime};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY, HANDLE};
use windows_sys::Win32::Security::{GetLengthSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows_sys::Win32::System::Console::{CTRL_C_EVENT, SetConsoleCtrlHandler};
use windows_sys::Win32::System::Pipes::{GetNamedPipeServerProcessId, WaitNamedPipeW};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::core::BOOL;

use super::{ConnectError, Start};
use crate::locate::Place;
use crate::reach::Unreachable;
use crate::shell_path::has_a_scheme;

/// The longest pipe name Windows takes, `\\.\pipe\` included.
const MAX_PIPE_NAME: usize = 256;

/// How long to wait for a free pipe instance while the server is between two connections.
const BUSY_WAIT: Duration = Duration::from_secs(1);

pub(crate) struct Connection {
    pipe: Arc<NamedPipeClient>,
}

impl Connection {
    /// The same pipe again. Overlapped I/O lets one thread wait in a read while another writes.
    pub(crate) fn try_clone(&self) -> io::Result<Self> {
        Ok(Self {
            pipe: Arc::clone(&self.pipe),
        })
    }
}

/// Waited out on the runtime, on whichever thread asks: several may, and one of them drives it for all.
impl Read for Connection {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let runtime = runtime().ok_or_else(|| io::Error::other("no runtime"))?;
        let read = runtime.block_on(async {
            loop {
                self.pipe.readable().await?;
                match self.pipe.try_read(buffer) {
                    // It said it's ready and wasn't.
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => {}
                    read => return read,
                }
            }
        });
        match read {
            // A pipe's end is an error here, where a socket's is a read of nothing.
            Err(err) if err.kind() == io::ErrorKind::BrokenPipe => Ok(0),
            read => read,
        }
    }
}

impl Write for Connection {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let runtime = runtime().ok_or_else(|| io::Error::other("no runtime"))?;
        runtime.block_on(async {
            loop {
                self.pipe.writable().await?;
                match self.pipe.try_write(bytes) {
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => {}
                    written => return written,
                }
            }
        })
    }

    /// A pipe holds nothing back.
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) const SEPARATORS: &[char] = &['\\', '/'];
pub(crate) const SEPARATOR: &str = r"\";
/// A `\` separates in a scope too, so quotes alone make a character plain.
pub(crate) const SCOPE_ESCAPES: &[char] = &[];

/// A `/x` is a path on a share or a phone to Cmdr, so it's whole. A `\x` and a `C:x` start from a drive's
/// current folder, which only the shell knows.
pub(crate) fn start_of(typed: &str) -> Start {
    let after_a_drive = match typed.as_bytes() {
        [drive, b':', ..] if drive.is_ascii_alphabetic() => Some(&typed[2..]),
        _ => None,
    };
    if typed.starts_with('/') || typed.starts_with(r"\\") {
        return Start::Whole;
    }
    if let Some(rest) = after_a_drive {
        return match rest.starts_with(SEPARATORS) {
            true => Start::Whole,
            false => Start::Unclear,
        };
    }
    if typed.starts_with('\\') {
        Start::Unclear
    } else if typed == "~" || typed.starts_with("~/") || typed.starts_with(r"~\") || has_a_scheme(typed) {
        Start::HomeOrScheme
    } else {
        Start::Here
    }
}

pub(crate) fn escaped_for_a_scope(path: &str) -> String {
    match path.contains([',', '"', '\'']) {
        true => format!("\"{}\"", path.replace('"', r#""'"'""#)),
        false => path.to_string(),
    }
}

fn runtime() -> Option<&'static Runtime> {
    static RUNTIME: OnceLock<Option<Runtime>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| Builder::new_current_thread().enable_io().build().ok())
        .as_ref()
}

pub(crate) fn connect(data_dir: &Path) -> Result<Connection, ConnectError> {
    let runtime = runtime().ok_or(ConnectError::Other)?;
    let _entered = runtime.enter();
    let name = pipe_name(data_dir);
    if name.encode_utf16().count() > MAX_PIPE_NAME {
        return Err(ConnectError::AddressTooLong);
    }
    let pipe = match ClientOptions::new().open(&name) {
        Ok(pipe) => pipe,
        Err(err) if is_os_error(&err, ERROR_PIPE_BUSY) => {
            let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            let wait_ms = u32::try_from(BUSY_WAIT.as_millis()).unwrap_or(u32::MAX);
            // SAFETY: `wide` is a NUL-terminated UTF-16 string that outlives the call.
            let freed = unsafe { WaitNamedPipeW(wide.as_ptr(), wait_ms) } != 0;
            match freed {
                true => ClientOptions::new().open(&name).map_err(|err| match why_not(&err) {
                    ConnectError::Blocked => ConnectError::Blocked,
                    // Another client took the free instance, or the server left.
                    _ => ConnectError::NotListening,
                })?,
                false => return Err(ConnectError::NotListening),
            }
        }
        Err(err) => return Err(why_not(&err)),
    };
    match served_by_this_user(pipe.as_raw_handle()) {
        true => Ok(Connection { pipe: Arc::new(pipe) }),
        false => Err(ConnectError::NotOurs),
    }
}

/// What the OS's answer to opening the pipe says about it.
fn why_not(err: &io::Error) -> ConnectError {
    if is_os_error(err, ERROR_FILE_NOT_FOUND) {
        ConnectError::NotListening
    } else if is_os_error(err, ERROR_ACCESS_DENIED) {
        ConnectError::Blocked
    } else {
        ConnectError::Other
    }
}

pub(crate) fn address(data_dir: &Path) -> String {
    pipe_name(data_dir)
}

/// What Ctrl-C runs. Windows calls a plain function on a thread of its own, so what it runs is here.
static ON_CTRL_C: Mutex<Option<Box<dyn Fn() + Send>>> = Mutex::new(None);

pub(crate) fn on_ctrl_c(told: Box<dyn Fn() + Send>) {
    *ON_CTRL_C.lock().unwrap_or_else(PoisonError::into_inner) = Some(told);
    // SAFETY: `handle_ctrl` is a function that lives as long as the process.
    unsafe { SetConsoleCtrlHandler(Some(handle_ctrl), 1) };
}

/// Only Ctrl-C: a closed console and a sign-out end the process as they always do.
unsafe extern "system" fn handle_ctrl(event: u32) -> BOOL {
    if event != CTRL_C_EVENT {
        return 0;
    }
    let on_ctrl_c = ON_CTRL_C.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(told) = on_ctrl_c.as_ref() {
        told();
    }
    1
}

/// Windows has no signal to end by, so it's the code alone.
pub(crate) fn end_as_ctrl_c_does() -> ! {
    std::process::exit(130)
}

/// Pump until either side closes. A pipe has no half-close, so stdin's EOF (the client is done,
/// per MCP's stdio shutdown) ends the process.
pub(crate) fn run(connection: Connection) -> io::Result<()> {
    let runtime = runtime().ok_or_else(|| io::Error::other("no runtime"))?;
    let pipe = Arc::into_inner(connection.pipe).ok_or_else(|| io::Error::other("the pipe is in use"))?;
    runtime.block_on(async move {
        let (mut from_cmdr, mut to_cmdr) = tokio::io::split(pipe);
        let up = async move {
            let copied = tokio::io::copy(&mut tokio::io::stdin(), &mut to_cmdr).await;
            copied.map(|_| ())
        };
        let down = async move {
            let mut stdout = tokio::io::stdout();
            let mut buffer = vec![0u8; 64 * 1024];
            loop {
                let read = from_cmdr.read(&mut buffer).await?;
                if read == 0 {
                    return Ok(());
                }
                stdout.write_all(&buffer[..read]).await?;
                stdout.flush().await?;
            }
        };
        tokio::select! {
            result = up => result,
            result = down => result,
        }
    })
}

fn is_os_error(err: &io::Error, code: u32) -> bool {
    err.raw_os_error() == i32::try_from(code).ok()
}

/// Whether the process serving `pipe` runs as the same user as this one. Fails closed.
fn served_by_this_user(pipe: std::os::windows::io::RawHandle) -> bool {
    let mut server_pid = 0u32;
    // SAFETY: `pipe` is a live pipe handle owned by the caller; `server_pid` is a valid out pointer.
    if unsafe { GetNamedPipeServerProcessId(pipe as HANDLE, &raw mut server_pid) } == 0 {
        return false;
    }
    // SAFETY: plain call; a null handle (failure) is checked below.
    let server = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, server_pid) };
    if server.is_null() {
        return false;
    }
    let theirs = user_sid_of_process(server);
    // SAFETY: `server` is a handle this function opened and nothing else owns.
    unsafe { CloseHandle(server) };
    // SAFETY: the pseudo-handle for this process needs no closing.
    let ours = user_sid_of_process(unsafe { GetCurrentProcess() });
    matches!((theirs, ours), (Some(theirs), Some(ours)) if theirs == ours)
}

/// The user SID of `process`'s token, as bytes.
fn user_sid_of_process(process: HANDLE) -> Option<Vec<u8>> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: `process` is a valid process handle; `token` is a valid out pointer.
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &raw mut token) } == 0 {
        return None;
    }
    let sid = user_sid_of_token(token);
    // SAFETY: `token` was opened above and nothing else owns it.
    unsafe { CloseHandle(token) };
    sid
}

fn user_sid_of_token(token: HANDLE) -> Option<Vec<u8>> {
    let mut needed = 0u32;
    // SAFETY: a size query: a null buffer of length 0, with `needed` as the out pointer.
    unsafe { GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &raw mut needed) };
    if needed == 0 {
        return None;
    }
    // `u64`s, so the buffer is aligned for `TOKEN_USER`.
    let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
    // SAFETY: `buffer` is writable for at least `needed` bytes and aligned for `TOKEN_USER`.
    let ok = unsafe { GetTokenInformation(token, TokenUser, buffer.as_mut_ptr().cast(), needed, &raw mut needed) };
    if ok == 0 {
        return None;
    }
    // SAFETY: the call above filled `buffer` with a `TOKEN_USER` whose SID points inside it.
    let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    let sid = user.User.Sid;
    // SAFETY: `sid` is a valid SID inside `buffer`, which is still alive.
    let length = unsafe { GetLengthSid(sid) } as usize;
    // SAFETY: `sid` points at `length` readable bytes inside `buffer`.
    Some(unsafe { std::slice::from_raw_parts(sid.cast::<u8>(), length) }.to_vec())
}

/// No package ships this command here yet, so there's nothing it knows how to start. A
/// `CMDR_BUNDLE_ID` names an app this OS has no way to find by id.
pub(crate) fn start(place: &Place) -> Result<(), Unreachable> {
    match place.bundle_id_override {
        Some(_) => Err(Unreachable::NotFound),
        None => Err(Unreachable::CantStartHere),
    }
}

pub(crate) fn already_running(_place: &Place) -> bool {
    false
}

pub(crate) fn delegate(_args: &[OsString], verbs_run: bool) -> ExitCode {
    let _ = writeln!(
        io::stderr(),
        "cmdr: on this system the command {}",
        match verbs_run {
            true => "knows `cmdr mcp` and its verbs so far, and can't open a path yet",
            false => "only knows `cmdr mcp` so far",
        }
    );
    ExitCode::from(2)
}

/// `%APPDATA%` (Roaming), as `dirs::data_dir()` reads it.
pub(crate) fn os_data_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .filter(|value| !value.is_empty())
        // allowed-native-text: APPDATA is a native path the OS hands over
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::windows::named_pipe::ServerOptions;

    #[test]
    fn a_path_starts_where_windows_says() {
        for (typed, start) in [
            (r"C:\notes", Start::Whole),
            ("c:/notes", Start::Whole),
            (r"\\testnas.local\share", Start::Whole),
            ("/DCIM", Start::Whole),
            ("C:notes", Start::Unclear),
            ("C:", Start::Unclear),
            (r"\notes", Start::Unclear),
            (r"~\notes", Start::HomeOrScheme),
            ("mtp://phone/DCIM", Start::HomeOrScheme),
            ("~notes", Start::Here),
            (r"notes\a.txt", Start::Here),
        ] {
            assert_eq!(start_of(typed), start, "{typed}");
        }
        assert_eq!(escaped_for_a_scope(r"C:\a,b"), r#""C:\a,b""#);
        assert_eq!(escaped_for_a_scope(r"C:\a b"), r"C:\a b");
    }

    #[test]
    fn no_pipe_reads_as_nobody_listening() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert_eq!(connect(dir.path()).err(), Some(ConnectError::NotListening));
    }

    /// A Cmdr that hangs: the read waits on its own thread, and a write gets through beside it.
    #[test]
    fn a_read_that_waits_holds_up_no_write() {
        let dir = tempfile::tempdir().expect("tempdir");
        let runtime = runtime().expect("a runtime");
        let entered = runtime.enter();
        let mut server = ServerOptions::new().create(pipe_name(dir.path())).expect("a pipe");
        let mut connection = connect(dir.path()).expect("connects");
        drop(entered);
        let mut reads = connection.try_clone().expect("the same pipe");
        let reader = std::thread::spawn(move || {
            let mut buffer = [0; 8];
            reads.read(&mut buffer).map(|read| buffer[..read].to_vec())
        });
        connection.write_all(b"hello").expect("writes");
        let mut heard = [0; 5];
        runtime
            .block_on(async {
                server.connect().await?;
                server.read_exact(&mut heard).await?;
                server.write_all(b"welcome").await
            })
            .expect("the server hears it and answers");
        assert_eq!(&heard, b"hello");
        assert_eq!(reader.join().expect("the reader ends").expect("reads"), b"welcome");
    }

    /// A pipe that hands nothing out denies a client that asks to read, with the code a sandbox's
    /// refusal has.
    #[test]
    fn a_pipe_that_denies_access_is_blocked() {
        let dir = tempfile::tempdir().expect("tempdir");
        let _entered = runtime().expect("a runtime").enter();
        let _server = ServerOptions::new()
            .access_outbound(false)
            .create(pipe_name(dir.path()))
            .expect("a pipe");
        assert_eq!(connect(dir.path()).err(), Some(ConnectError::Blocked));
    }
}
