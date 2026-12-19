//! Windows: the pipe client's pid, opened at once and held so the pid can't be reused, its image
//! path, and (when it's our `cmdr`) its parent's path and Authenticode signer. A same-user process
//! can spoof the parent, steal the pipe handle, or inject code, so the level is a label
//! (`socket-peer-identity-windows-linux.md` § Windows). Only embedded signatures are read: a
//! catalog-signed parent (PowerShell, other Windows binaries) reads as unsigned.

use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::net::windows::named_pipe::NamedPipeServer;
use windows_sys::Win32::Foundation::{FILETIME, HANDLE, INVALID_HANDLE_VALUE, WAIT_TIMEOUT};
use windows_sys::Win32::Security::Cryptography::{CERT_NAME_SIMPLE_DISPLAY_TYPE, CertGetNameStringW};
use windows_sys::Win32::Security::WinTrust::{
    WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_FILE_INFO, WTD_CHOICE_FILE, WTD_REVOKE_NONE,
    WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE, WTHelperGetProvSignerFromChain,
    WTHelperProvDataFromStateData, WinVerifyTrust,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Pipes::GetNamedPipeClientProcessId;
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    QueryFullProcessImageNameW, WaitForSingleObject,
};

use crate::mcp::socket::peer::{AgentLabel, PeerIdentity, PeerPin};
use crate::mcp::socket::platform::signing::{SigningFacts, level_from};

/// Programs whose signature says nothing about the script they run.
const INTERPRETERS: [&str; 8] = [
    "node",
    "python",
    "pythonw",
    "powershell",
    "pwsh",
    "cmd",
    "wscript",
    "cscript",
];

/// Our own forwarder, by name: unsigned on Windows so far, so `cmdr`'s parent is taken as the agent.
fn named_like_cmdr(path: &Path) -> bool {
    let stem = path.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default();
    stem.eq_ignore_ascii_case("cmdr") || stem.eq_ignore_ascii_case("cmdr-cli")
}

pub(super) fn identify(pipe: &NamedPipeServer) -> Option<(PeerIdentity, Arc<dyn PeerPin>)> {
    let mut pid = 0u32;
    // SAFETY: `pipe` is a connected pipe handle; `pid` is a valid out pointer.
    if unsafe { GetNamedPipeClientProcessId(pipe.as_raw_handle() as HANDLE, &raw mut pid) } == 0 {
        return None;
    }
    let peer = open_process(pid)?;
    let peer_path = image_path(&peer)?;
    let pin = Arc::new(ProcessPin { process: peer });
    let agent_path = match named_like_cmdr(&peer_path) {
        true => parent_path(pid, &pin.process),
        false => Some(peer_path),
    };
    let Some(agent_path) = agent_path else {
        // `cmdr`'s parent is gone, or a younger process now holds its pid.
        return Some((PeerIdentity::unknown(), pin));
    };
    let signer = authenticode_signer(&agent_path);
    let facts = SigningFacts {
        trusted_signature: signer.is_some(),
        named_publisher: signer.is_some(),
        resists_injection: !is_interpreter(&agent_path),
        launched_as_an_app: true,
    };
    let identity = PeerIdentity {
        peer_is_cmdr: false,
        level: level_from(facts),
        agent: AgentLabel {
            path: Some(agent_path),
            identifier: None,
            signer,
        },
    };
    Some((identity, pin))
}

/// The client process, held open from accept: the pid stays its own, and the pin asks whether
/// it's still running.
struct ProcessPin {
    process: OwnedHandle,
}

impl PeerPin for ProcessPin {
    fn still_the_same(&self) -> bool {
        // SAFETY: `process` is a live handle opened with `PROCESS_SYNCHRONIZE`.
        unsafe { WaitForSingleObject(self.process.as_raw_handle() as HANDLE, 0) == WAIT_TIMEOUT }
    }
}

fn open_process(pid: u32) -> Option<OwnedHandle> {
    // SAFETY: plain call; a null handle (failure) is checked.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, 0, pid) };
    // SAFETY: a non-null handle this call opened, owned by nothing else.
    (!handle.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn image_path(process: &OwnedHandle) -> Option<PathBuf> {
    let mut buffer = vec![0u16; 32_768];
    let mut size = u32::try_from(buffer.len()).ok()?;
    // SAFETY: `buffer` is writable for `size` UTF-16 units; `size` is a valid in/out pointer.
    let ok = unsafe {
        QueryFullProcessImageNameW(
            process.as_raw_handle() as HANDLE,
            PROCESS_NAME_WIN32,
            buffer.as_mut_ptr(),
            &raw mut size,
        )
    };
    if ok == 0 {
        return None;
    }
    buffer.truncate(size as usize);
    Some(PathBuf::from(OsString::from_wide(&buffer)))
}

/// The parent's image path, only when the parent started before the child: a pid recycled
/// after the real parent exited would be younger.
fn parent_path(child_pid: u32, child: &OwnedHandle) -> Option<PathBuf> {
    let parent_pid = parent_pid(child_pid)?;
    let parent = open_process(parent_pid)?;
    let started_first = creation_time(&parent)? <= creation_time(child)?;
    started_first.then(|| image_path(&parent)).flatten()
}

fn parent_pid(pid: u32) -> Option<u32> {
    // SAFETY: plain call; `INVALID_HANDLE_VALUE` (failure) is checked.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return None;
    }
    // SAFETY: a snapshot handle this call opened, owned by nothing else.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    let mut entry = PROCESSENTRY32W {
        dwSize: u32::try_from(size_of::<PROCESSENTRY32W>()).ok()?,
        ..Default::default()
    };
    let raw = snapshot.as_raw_handle() as HANDLE;
    // SAFETY: `raw` is a live snapshot; `entry` has its `dwSize` set as the API requires.
    let mut more = unsafe { Process32FirstW(raw, &raw mut entry) } != 0;
    while more {
        if entry.th32ProcessID == pid {
            return Some(entry.th32ParentProcessID);
        }
        // SAFETY: as above.
        more = unsafe { Process32NextW(raw, &raw mut entry) } != 0;
    }
    None
}

fn creation_time(process: &OwnedHandle) -> Option<u64> {
    let (mut created, mut exited, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: a live process handle and four valid out pointers.
    let ok = unsafe {
        GetProcessTimes(
            process.as_raw_handle() as HANDLE,
            &raw mut created,
            &raw mut exited,
            &raw mut kernel,
            &raw mut user,
        )
    };
    (ok != 0).then(|| (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
}

fn is_interpreter(path: &Path) -> bool {
    let stem = path.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default();
    INTERPRETERS.iter().any(|name| stem.eq_ignore_ascii_case(name))
}

/// The signer's display name when `path` carries an embedded Authenticode signature that chains
/// to a trusted root; `None` for unsigned, untrusted (a self-signed certificate's name is readable
/// but proves nothing), or catalog-signed files.
fn authenticode_signer(path: &Path) -> Option<String> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: u32::try_from(size_of::<WINTRUST_FILE_INFO>()).ok()?,
        pcwszFilePath: wide.as_ptr(),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: u32::try_from(size_of::<WINTRUST_DATA>()).ok()?,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        dwStateAction: WTD_STATEACTION_VERIFY,
        ..Default::default()
    };
    data.Anonymous.pFile = &raw mut file;
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // SAFETY: `data` and `file` are fully initialized and outlive both calls; `wide` is a
    // NUL-terminated path that outlives them too.
    let trusted = unsafe { WinVerifyTrust(std::ptr::null_mut(), &raw mut action, (&raw mut data).cast()) } == 0;
    let signer = if trusted { signer_name(data.hWVTStateData) } else { None };
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    // SAFETY: closes the state the verify call opened, with the same structures.
    unsafe { WinVerifyTrust(std::ptr::null_mut(), &raw mut action, (&raw mut data).cast()) };
    signer
}

fn signer_name(state: HANDLE) -> Option<String> {
    // SAFETY: `state` is the verify call's open state data.
    let provider = unsafe { WTHelperProvDataFromStateData(state) };
    if provider.is_null() {
        return None;
    }
    // SAFETY: `provider` is valid while the state is open; signer 0, no countersigner.
    let signer = unsafe { WTHelperGetProvSignerFromChain(provider, 0, 0, 0) };
    if signer.is_null() {
        return None;
    }
    // SAFETY: `signer` is valid while the state is open.
    let signer = unsafe { &*signer };
    if signer.csCertChain == 0 || signer.pasCertChain.is_null() {
        return None;
    }
    // SAFETY: the chain holds `csCertChain` entries; entry 0 is the leaf.
    let leaf = unsafe { (*signer.pasCertChain).pCert };
    if leaf.is_null() {
        return None;
    }
    let mut name = vec![0u16; 512];
    let capacity = u32::try_from(name.len()).ok()?;
    // SAFETY: `leaf` is a live certificate context; `name` is writable for `capacity` units.
    let written = unsafe {
        CertGetNameStringW(
            leaf,
            CERT_NAME_SIMPLE_DISPLAY_TYPE,
            0,
            std::ptr::null(),
            name.as_mut_ptr(),
            capacity,
        )
    };
    // `written` counts the NUL; 1 means an empty name.
    let length = (written as usize).checked_sub(1).filter(|length| *length > 0)?;
    Some(String::from_utf16_lossy(&name[..length]))
}
