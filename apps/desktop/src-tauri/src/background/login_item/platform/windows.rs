//! Windows: the per-user `Run` key, which Explorer reads at sign-in and which Task Manager's
//! Startup apps tab lists (and can switch off without telling us, so the row reads through).
//!
//! Unverified on a real Windows sign-in, and on the Store's packaged build, which Windows may
//! start only through a `StartupTask` declared in its manifest (`DETAILS.md` § Start at login).

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW};

use crate::background::login_item::LoginItemState;
use crate::platform::registry::{HKEY_CURRENT_USER, read_string, wide};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE_NAME: &str = "Cmdr";

pub(crate) fn state() -> LoginItemState {
    if std::env::current_exe().is_err() {
        return LoginItemState::Unavailable;
    }
    match read_string(HKEY_CURRENT_USER, RUN_KEY, VALUE_NAME) {
        Some(_) => LoginItemState::On,
        None => LoginItemState::Off,
    }
}

pub(crate) fn set_enabled(enabled: bool) -> Result<(), String> {
    let subkey = wide(RUN_KEY);
    let name = wide(VALUE_NAME);
    if !enabled {
        // SAFETY: both strings are NUL-terminated UTF-16 alive for the call.
        let status = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, subkey.as_ptr(), name.as_ptr()) };
        return match status {
            ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
            code => Err(format!("the registry refused to remove the Run value (code {code})")),
        };
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let line = wide(&super::command_line::command_line(&exe.to_string_lossy(), false));
    let bytes = u32::try_from(line.len() * 2).map_err(|e| e.to_string())?;
    // SAFETY: the key and value names are NUL-terminated UTF-16; `line` is a NUL-terminated
    // UTF-16 string whose byte length (terminator included, as `REG_SZ` wants) is `bytes`.
    let status = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            name.as_ptr(),
            REG_SZ,
            line.as_ptr().cast(),
            bytes,
        )
    };
    match status {
        ERROR_SUCCESS => Ok(()),
        code => Err(format!("the registry refused the Run value (code {code})")),
    }
}
