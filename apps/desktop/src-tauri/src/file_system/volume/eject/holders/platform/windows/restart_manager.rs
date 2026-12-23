//! The Restart Manager's description of a running process: the name a person knows it by ("Windows
//! PowerShell", ❌ not `powershell.exe`) and what type of program it is. Asked by process, so it
//! opens no file on the drive being ejected. ❌ Never `RmShutdown`: Cmdr closes nobody's program.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS, FILETIME, HANDLE};
use windows_sys::Win32::System::RestartManager::{
    CCH_RM_SESSION_KEY, RM_APP_TYPE, RM_PROCESS_INFO, RM_UNIQUE_PROCESS, RmConsole, RmCritical, RmEndSession,
    RmGetList, RmMainWindow, RmOtherWindow, RmRegisterResources, RmStartSession,
};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, IsProcessCritical, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};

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
    let asked: Vec<Asked> = pids.iter().filter_map(|&pid| ask_about(pid)).collect();
    if asked.is_empty() {
        return Ok(Vec::new());
    }
    let processes: Vec<RM_UNIQUE_PROCESS> = asked.iter().map(|asked| asked.process).collect();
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
    Ok(asked
        .iter()
        .filter_map(|asked| {
            // One `svchost.exe` answers a row per service it hosts, all of one type.
            let row = rows
                .iter()
                .find(|row| row.Process.dwProcessId == asked.process.dwProcessId)?;
            let what = classify(row.ApplicationType, &from_wide(&row.strAppName), asked.is_critical);
            Some((asked.process.dwProcessId, what))
        })
        .collect())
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

/// A process the Restart Manager is asked about.
struct Asked {
    /// The pid with its start time, which is how the Restart Manager tells it from a later process
    /// that took the same pid.
    process: RM_UNIQUE_PROCESS,
    /// Whether Windows stops without it. `false` when Windows wouldn't say.
    is_critical: bool,
}

/// What asking about `pid` takes, `None` when it ended or Cmdr may not open it.
fn ask_about(pid: u32) -> Option<Asked> {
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
    if read == 0 {
        return None;
    }
    let mut critical = 0;
    // SAFETY: a live handle with the access the call asks for, and a valid out pointer.
    let answered = unsafe { IsProcessCritical(process.as_raw_handle() as HANDLE, &mut critical) };
    Some(Asked {
        process: RM_UNIQUE_PROCESS {
            dwProcessId: pid,
            ProcessStartTime: started,
        },
        is_critical: answered != 0 && critical != 0,
    })
}

/// What a row means to the refusal's sentence.
///
/// - A program with a window is an app to close; a console program a tool.
/// - ❗ File Explorer is `Unclassified` under `explorer.exe`: a window showing the drive lets go when
///   Windows asks (with only that open, `FSCTL_LOCK_VOLUME` succeeds at once: Windows 10 22H2, an
///   exFAT VHD, 2026-12-23), so it's rarely what refused, and must ❌ never outrank the program that did.
/// - A process Windows itself calls critical is Windows. ❗ `RmCritical` alone ❌ isn't that: it also
///   covers "the current user may not have permission to shut down the process" (learn.microsoft.com
///   `RM_APP_TYPE`, read 2026-12-23), so an editor run as administrator would read "Windows is still
///   using something there. Wait a minute", which never helps. Without `is_critical` it's
///   `Unclassified` under its executable's name.
/// - ❗ A service and a background process with no window (`RmUnknownApp`) are `Unclassified` under
///   their executable's name, which is what the "a process called …" sentence promises. ❌ Not a
///   service's own name: one `svchost.exe` can host several, and nothing says which has the file
///   open. ❌ Nor Windows: any vendor can install a service.
pub(super) fn classify(app_type: RM_APP_TYPE, app_name: &str, is_critical: bool) -> Classified {
    #[expect(non_upper_case_globals, reason = "the Restart Manager's own constant names")]
    let (kind, takes_name) = match app_type {
        RmMainWindow | RmOtherWindow => (HolderKind::App, true),
        RmConsole => (HolderKind::Tool, true),
        RmCritical if is_critical => (HolderKind::System, false),
        _ => (HolderKind::Unclassified, false),
    };
    Classified {
        name: (takes_name && !app_name.trim().is_empty()).then(|| app_name.trim().to_owned()),
        bundle_id: None,
        kind,
    }
}
