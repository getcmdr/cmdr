//! A mounted VHD or VHDX that Cmdr can't detach itself, ejected the way File Explorer does: the
//! Shell's own Eject verb on the drive, through the drive's context menu.
//!
//! - **Why**: `DetachVirtualDisk` wants `SE_MANAGE_VOLUME_NAME`, which an unelevated token lacks
//!   (error 1314, `ERROR_PRIVILEGE_NOT_HELD`), while Explorer's Eject on the same drive with the
//!   same token detaches it (verified on Windows 11 with a debug build at `260f3ce468`, a VHD
//!   through `Shell.Application`'s `InvokeVerb('Eject')`, 2026-12-08). `CM_Request_Device_EjectW`
//!   doesn't detach an image (`cmdr_fs::volume::windows_eject`), so the Shell is the unprivileged
//!   route. An elevated Cmdr never gets here: its own detach succeeds.
//! - **Order**: Cmdr's own lock ran first (`windows.rs::detach_image`), so a held file already
//!   answered "still in use". The lock and every image handle close before the verb, which takes
//!   its own lock.
//! - **No UI, and no trust in the verb alone**: `CMIC_MASK_FLAG_NO_UI` keeps Explorer's "Problem
//!   ejecting" dialog out of Cmdr's window, so a refusal can come back as a success. The drive must
//!   actually leave within [`SETTLE`]; one that stays is asked about holders again (a file opened
//!   in the gap still reads as a veto), and otherwise is the typed `NotPossible`.

use std::time::{Duration, Instant};

use cmdr_fs::app_path::AppPath;
use windows::Win32::UI::Shell::{
    BHID_SFUIObject, CMF_NORMAL, CMINVOKECOMMANDINFO, IContextMenu, IShellItem, SEE_MASK_FLAG_NO_UI,
    SHCreateItemFromParsingName,
};
use windows::Win32::UI::WindowsAndMessaging::{CreatePopupMenu, DestroyMenu, SW_HIDE};
use windows::core::{HSTRING, PCSTR};

use super::drive_flight::RequestAnswer;
use crate::volumes::storage::volume_device;

/// How long the drive gets to leave after the verb answered.
const SETTLE: Duration = Duration::from_secs(10);
const SETTLE_STEP: Duration = Duration::from_millis(100);

/// `CMIC_MASK_FLAG_NO_UI`, which the `windows` crate doesn't name: the same bit as
/// `SEE_MASK_FLAG_NO_UI` (`shobjidl_core.h`: `#define CMIC_MASK_FLAG_NO_UI SEE_MASK_FLAG_NO_UI`).
const CMIC_MASK_FLAG_NO_UI: u32 = SEE_MASK_FLAG_NO_UI;

/// The drive menu's canonical verb, the one `InvokeVerb('Eject')` reaches. NUL-terminated ANSI.
const EJECT_VERB: &[u8] = b"Eject\0";

/// Ejects the drive at app root `root` (its volume `device`) through the Shell, and answers only
/// once the drive left, or with `holders`' veto when it stayed.
pub(super) fn eject(root: &str, device: &[u16], holders: impl FnOnce() -> Option<RequestAnswer>) -> RequestAnswer {
    let Some(drive) = shell_root(root) else {
        return not_possible("the drive has no path the Shell takes");
    };
    let Some(invoked) =
        cmdr_os_shell::platform::windows::shell::blocking_on_shell_thread("drive-eject-shell", move || {
            invoke_eject(&drive)
        })
    else {
        return not_possible("the Shell's Eject couldn't run");
    };
    verdict(invoked, || left_within(root, device, SETTLE), holders)
}

/// What the verb's answer, the drive's presence, and a fresh holder check mean, in that order.
fn verdict(
    invoked: Result<(), i32>,
    left: impl FnOnce() -> bool,
    holders: impl FnOnce() -> Option<RequestAnswer>,
) -> RequestAnswer {
    if invoked.is_ok() && left() {
        return RequestAnswer::Ejected;
    }
    if let Some(veto) = holders() {
        return veto;
    }
    match invoked {
        Ok(()) => not_possible("the Shell's Eject answered, but the image stayed attached"),
        Err(hresult) => not_possible(format!("the Shell's Eject refused ({hresult:#010x})")),
    }
}

/// Whether the drive letter stopped naming `device` within `bound`. Bounded and short: the
/// verb's detach is synchronous in practice, this covers its tail.
fn left_within(root: &str, device: &[u16], bound: Duration) -> bool {
    let until = Instant::now() + bound;
    loop {
        if volume_device(root).as_deref() != Some(device) {
            return true;
        }
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(SETTLE_STEP);
    }
}

/// `T:\` for the app root `T:/`: the drive's own Shell item, trailing separator and all.
fn shell_root(root: &str) -> Option<String> {
    let native = AppPath::from_normalized(root).ok()?.to_native_plain().ok()?;
    let mut native = native.to_string_lossy().into_owned();
    if !native.ends_with('\\') {
        native.push('\\');
    }
    Some(native)
}

/// The drive's context menu, asked for its Eject verb with no UI. Runs in the apartment
/// `blocking_on_shell_thread` entered.
fn invoke_eject(drive: &str) -> Result<(), i32> {
    // SAFETY: a live NUL-terminated `HSTRING` for the call; no bind context.
    let item: IShellItem =
        unsafe { SHCreateItemFromParsingName(&HSTRING::from(drive), None) }.map_err(|e| e.code().0)?;
    // SAFETY: `BHID_SFUIObject` is a static GUID; it asks the item for the context menu
    // Explorer's right-click shows.
    let menu: IContextMenu = unsafe { item.BindToHandler(None, &BHID_SFUIObject) }.map_err(|e| e.code().0)?;
    // SAFETY: no arguments; the menu is destroyed below, once.
    let popup = unsafe { CreatePopupMenu() }.map_err(|e| e.code().0)?;
    // SAFETY: `popup` is the live menu just created; the id range is the documented span.
    let queried = unsafe { menu.QueryContextMenu(popup, 0, 1, 0x7FFF, CMF_NORMAL) };
    let invoked = if queried.is_err() {
        Err(queried.0)
    } else {
        let info = CMINVOKECOMMANDINFO {
            cbSize: u32::try_from(size_of::<CMINVOKECOMMANDINFO>()).unwrap_or(u32::MAX),
            fMask: CMIC_MASK_FLAG_NO_UI,
            lpVerb: PCSTR(EJECT_VERB.as_ptr()),
            nShow: SW_HIDE.0,
            ..Default::default()
        };
        // SAFETY: `info` is a sized, initialized struct on this stack, and its verb a static
        // NUL-terminated string, both alive for the call.
        unsafe { menu.InvokeCommand(&info) }.map_err(|e| e.code().0)
    };
    // SAFETY: the menu created above, destroyed exactly once.
    if let Err(e) = unsafe { DestroyMenu(popup) } {
        log::debug!(target: "eject", "the Eject menu wasn't destroyed: {e}");
    }
    invoked
}

fn not_possible(detail: impl Into<String>) -> RequestAnswer {
    RequestAnswer::NotPossible { detail: detail.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vetoed() -> Option<RequestAnswer> {
        Some(RequestAnswer::Vetoed {
            detail: "held".to_owned(),
        })
    }

    #[test]
    fn only_a_drive_that_left_is_ejected() {
        assert_eq!(verdict(Ok(()), || true, || None), RequestAnswer::Ejected);
        assert!(matches!(
            verdict(Ok(()), || false, || None),
            RequestAnswer::NotPossible { .. }
        ));
    }

    /// A file opened between Cmdr's lock and the Shell's: still "something is in use".
    #[test]
    fn a_drive_that_stayed_is_asked_about_holders_again() {
        assert!(matches!(
            verdict(Ok(()), || false, vetoed),
            RequestAnswer::Vetoed { .. }
        ));
        assert!(matches!(
            verdict(Err(-1), || true, vetoed),
            RequestAnswer::Vetoed { .. }
        ));
        assert!(matches!(
            verdict(Err(-1), || true, || None),
            RequestAnswer::NotPossible { .. }
        ));
    }

    #[test]
    fn a_drive_root_is_the_drives_own_shell_item() {
        assert_eq!(shell_root("T:/").as_deref(), Some(r"T:\"));
    }
}
