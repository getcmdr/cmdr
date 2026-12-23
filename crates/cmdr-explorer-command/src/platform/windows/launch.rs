//! Starts the `Cmdr.exe` beside this DLL.

use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, HANDLE, HMODULE};
use windows::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW,
    GetModuleHandleExW,
};
use windows::Win32::System::Threading::{CreateProcessW, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, STARTUPINFOW};
use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;
use windows_core::{Error, HSTRING, Owned, PCWSTR, PWSTR, Result};

const EXE_NAME: &str = "Cmdr.exe";

/// The longest path Windows spells, the NUL included.
const LONGEST_PATH: usize = 32_767;

/// The full path of the `Cmdr.exe` in this DLL's own folder, without a NUL. The package puts them
/// side by side, so nothing here searches a path or reads a setting someone else could change.
pub(super) fn cmdr_exe() -> Result<Vec<u16>> {
    let mut path = own_path()?;
    let name_start = path
        .iter()
        .rposition(|&unit| unit == u16::from(b'\\'))
        .map_or(0, |at| at + 1);
    path.truncate(name_start);
    path.extend(EXE_NAME.encode_utf16());
    Ok(path)
}

/// Where this DLL was loaded from.
fn own_path() -> Result<Vec<u16>> {
    // Any address inside the DLL names it.
    static INSIDE: u16 = 0;
    let mut module = HMODULE::default();
    // SAFETY: with `FROM_ADDRESS` the second argument is an address, not a string, and `INSIDE`
    // is in this module. `UNCHANGED_REFCOUNT` takes no reference, so there's none to give back.
    unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            PCWSTR(&raw const INSIDE),
            &raw mut module,
        )
    }?;
    let mut path = vec![0u16; LONGEST_PATH];
    // SAFETY: `module` is this DLL, loaded while its code runs; the slice carries its own length.
    let length = unsafe { GetModuleFileNameW(Some(module), &mut path) } as usize;
    if length == 0 {
        return Err(Error::from_thread());
    }
    if length >= path.len() {
        return Err(ERROR_INSUFFICIENT_BUFFER.into());
    }
    path.truncate(length);
    Ok(path)
}

/// Starts `exe` with `line` (NUL-terminated, `command_line`'s) and returns without waiting on it.
pub(super) fn start(exe: &[u16], mut line: Vec<u16>) -> Result<()> {
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut process = PROCESS_INFORMATION::default();
    // SAFETY: every pointer is to a value alive through the call: `exe` as a NUL-terminated
    // `HSTRING`, `line` as a NUL-terminated buffer of our own, which the call may write to, and
    // the two structs, `startup` with its size set. No handle is inherited. No working folder is
    // named, so Cmdr doesn't hold the chosen one open.
    unsafe {
        CreateProcessW(
            &HSTRING::from_wide(exe),
            Some(PWSTR(line.as_mut_ptr())),
            None,
            None,
            false,
            PROCESS_CREATION_FLAGS::default(),
            None,
            None,
            &raw const startup,
            &raw mut process,
        )
    }?;
    // SAFETY: on success both are open handles this side owns; each `Owned` closes its one once.
    let _handles: [Owned<HANDLE>; 2] = unsafe { [Owned::new(process.hProcess), Owned::new(process.hThread)] };
    // Passes on the right to come to the front, if Explorer gave this process it: the new Cmdr
    // hands it to the running one (the app's `shell_open/platform/windows/pipe.rs`). Without it
    // the taskbar button flashes instead, so a refusal is no failure.
    // SAFETY: a plain call with a process id.
    let _ = unsafe { AllowSetForegroundWindow(process.dwProcessId) };
    Ok(())
}

#[cfg(test)]
#[path = "launch_tests.rs"]
mod tests;
