//! The Restart Manager's description of a running process: the name a person knows it by ("Windows
//! PowerShell", ❌ not `powershell.exe`) and what type of program it is. Asked by process, so it
//! opens no file on the drive being ejected. ❌ Never `RmShutdown`: Cmdr closes nobody's program.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS, FILETIME, HANDLE};
use windows_sys::Win32::System::RestartManager::{
    CCH_RM_SESSION_KEY, RM_APP_TYPE, RM_PROCESS_INFO, RM_UNIQUE_PROCESS, RmConsole, RmCritical, RmEndSession,
    RmGetList, RmMainWindow, RmOtherWindow, RmRegisterResources, RmService, RmStartSession,
};
use windows_sys::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

use super::super::super::HolderKind;
use super::super::super::facts::Classified;
use super::from_wide;

/// How often the list may grow under the call before giving up: each try is one more process that
/// registered in between.
const LIST_TRIES: usize = 4;

/// A Restart Manager session, ended on drop: a user has 64 of them at most.
struct Session(u32);

impl Session {
    fn start() -> Result<Self, u32> {
        let mut handle = 0;
        let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
        // SAFETY: `handle` is a valid out pointer, and `key` holds `CCH_RM_SESSION_KEY` units plus
        // the NUL, the size the docs ask for.
        match unsafe { RmStartSession(&mut handle, 0, key.as_mut_ptr()) } {
            ERROR_SUCCESS => Ok(Self(handle)),
            code => Err(code),
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: a session this struct started, ended exactly once.
        let ended = unsafe { RmEndSession(self.0) };
        if ended != ERROR_SUCCESS {
            log::debug!(target: "eject", "The Restart Manager session didn't end (error {ended})");
        }
    }
}

/// What the Restart Manager says about each of `pids` it knows. One it can't describe (it ended, or
/// Cmdr may not open it) is left out.
pub(super) fn describe(pids: &[u32]) -> Result<Vec<(u32, Classified)>, u32> {
    let processes: Vec<RM_UNIQUE_PROCESS> = pids.iter().filter_map(|&pid| unique_process(pid)).collect();
    if processes.is_empty() {
        return Ok(Vec::new());
    }
    let session = Session::start()?;
    let count = u32::try_from(processes.len()).unwrap_or(u32::MAX);
    // SAFETY: `processes` is a live array of `count` entries; no files and no services, so both
    // of those pointers may be null.
    let registered = unsafe {
        RmRegisterResources(
            session.0,
            0,
            std::ptr::null(),
            count,
            processes.as_ptr(),
            0,
            std::ptr::null(),
        )
    };
    if registered != ERROR_SUCCESS {
        return Err(registered);
    }
    let rows = affected(&session, processes.len())?;
    let mut described: Vec<(u32, Classified)> = Vec::new();
    for row in &rows {
        let pid = row.Process.dwProcessId;
        // One `svchost.exe` answers a row per service it hosts: the first one names it.
        if pids.contains(&pid) && !described.iter().any(|(seen, _)| *seen == pid) {
            described.push((pid, classify(row.ApplicationType, &from_wide(&row.strAppName))));
        }
    }
    Ok(described)
}

/// The session's list, given more room for as long as Windows asks for it.
fn affected(session: &Session, expected: usize) -> Result<Vec<RM_PROCESS_INFO>, u32> {
    let mut room = expected;
    for _ in 0..LIST_TRIES {
        let mut rows = vec![RM_PROCESS_INFO::default(); room];
        let mut filled = u32::try_from(rows.len()).unwrap_or(u32::MAX);
        let (mut needed, mut reasons) = (0, 0);
        // SAFETY: `rows` is writable for `filled` entries, which the call updates to how many it
        // wrote; the other three are valid out pointers.
        let listed = unsafe { RmGetList(session.0, &mut needed, &mut filled, rows.as_mut_ptr(), &mut reasons) };
        match listed {
            ERROR_SUCCESS => {
                rows.truncate(filled as usize);
                return Ok(rows);
            }
            ERROR_MORE_DATA => room = (needed as usize).max(room + 1),
            code => return Err(code),
        }
    }
    Err(ERROR_MORE_DATA)
}

/// `pid` with its start time, which is how the Restart Manager tells it from a later process that
/// took the same pid.
fn unique_process(pid: u32) -> Option<RM_UNIQUE_PROCESS> {
    // SAFETY: plain call; a null handle (failure) is checked.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return None;
    }
    // SAFETY: a non-null handle this call opened, owned by nothing else.
    let process = unsafe { OwnedHandle::from_raw_handle(process) };
    let mut started = FILETIME::default();
    let (mut exited, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    // SAFETY: a live process handle and four valid out pointers.
    let read = unsafe {
        GetProcessTimes(
            process.as_raw_handle() as HANDLE,
            &mut started,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    };
    (read != 0).then_some(RM_UNIQUE_PROCESS {
        dwProcessId: pid,
        ProcessStartTime: started,
    })
}

/// What a row means to the refusal's sentence.
///
/// - A program with a window is an app to close; a console program a tool.
/// - ❗ File Explorer is `Unclassified` under `explorer.exe`: showing a folder of the drive, it lets
///   go when Windows asks and watches again the moment the eject is refused, so it's on the list of
///   a refusal it didn't cause and must ❌ never outrank the program that did.
/// - A critical process is Windows itself.
/// - ❗ A service is `Unclassified` under its own name ("Windows Search"): nobody can close it like
///   an app, and calling it Windows would be a guess, since any vendor can install one.
/// - A background process with no window (`RmUnknownApp`) is `Unclassified` under its executable's
///   name, which is what the "a process called …" sentence promises.
pub(super) fn classify(app_type: RM_APP_TYPE, app_name: &str) -> Classified {
    #[expect(non_upper_case_globals, reason = "the Restart Manager's own constant names")]
    let (kind, takes_name) = match app_type {
        RmMainWindow | RmOtherWindow => (HolderKind::App, true),
        RmConsole => (HolderKind::Tool, true),
        RmCritical => (HolderKind::System, false),
        RmService => (HolderKind::Unclassified, true),
        _ => (HolderKind::Unclassified, false),
    };
    Classified {
        name: (takes_name && !app_name.trim().is_empty()).then(|| app_name.trim().to_owned()),
        bundle_id: None,
        kind,
    }
}
