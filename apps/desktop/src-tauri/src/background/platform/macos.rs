//! macOS: the Dock comes and goes with the window, the menu bar item is a template image, a
//! login launch is told apart by its Apple event, and a Dock click brings the window back.

use tauri::{AppHandle, RunEvent, Runtime, WebviewWindow, Wry};

use super::TrayStyle;
use crate::background::LOG_TARGET;

/// An E2E run keeps its `Prohibited` policy, which stops a test run taking the focus.
pub(crate) fn leave_dock<R: Runtime>(app: &AppHandle<R>) {
    #[cfg(test)]
    crate::test_support::note_effect("out of the Dock");
    if !crate::test_mode::is_e2e_mode()
        && let Err(e) = app.set_activation_policy(tauri::ActivationPolicy::Accessory)
    {
        log::warn!(target: LOG_TARGET, "couldn't take Cmdr out of the Dock: {e}");
    }
}

pub(crate) fn enter_dock(app: &AppHandle<Wry>) {
    if !crate::test_mode::is_e2e_mode()
        && let Err(e) = app.set_activation_policy(tauri::ActivationPolicy::Regular)
    {
        log::warn!(target: LOG_TARGET, "couldn't put Cmdr back in the Dock: {e}");
    }
}

/// The Services menu's selection responder attaches to the main `NSWindow`, which is new.
pub(crate) fn prepare_rebuilt_window(app: &AppHandle<Wry>, _window: &WebviewWindow<Wry>) {
    crate::services_menu::install(app);
}

/// macOS starts a login item with an open-application Apple event whose property data says
/// "launched as a login item" (`keyAELaunchedAsLogInItem`). Tauri's `setup` runs inside
/// `applicationDidFinishLaunching:`, where that event is still the current one.
///
/// Unverified end to end: only a signed bundle registered through `SMAppService` and started by
/// a real login can show it (`../DETAILS.md` § "What isn't verified"). If it never matches, the
/// window opens at login, which is the old behavior and nothing worse.
pub(crate) fn launched_as_login_item() -> bool {
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager};

    /// `kAEOpenApplication`, `'oapp'`.
    const OPEN_APPLICATION: u32 = u32::from_be_bytes(*b"oapp");
    /// `keyAEPropData`, `'prdt'`.
    const PROP_DATA: u32 = u32::from_be_bytes(*b"prdt");
    /// `keyAELaunchedAsLogInItem`, `'lgit'`.
    const LAUNCHED_AS_LOGIN_ITEM: u32 = u32::from_be_bytes(*b"lgit");

    let manager = NSAppleEventManager::sharedAppleEventManager();
    let Some(event) = manager.currentAppleEvent() else {
        return false;
    };
    // The three getters by message: their typed bindings sit behind objc2-foundation's
    // `objc2-core-services` feature, which re-resolves the lockfile for three `u32`s.
    // SAFETY: `eventID` returns an `AEEventID` (`FourCharCode`, a `u32`) and takes nothing.
    let event_id: u32 = unsafe { msg_send![&*event, eventID] };
    if event_id != OPEN_APPLICATION {
        return false;
    }
    // SAFETY: `paramDescriptorForKeyword:` takes an `AEKeyword` (`u32`) and returns a nullable
    // descriptor, autoreleased, which `Retained` takes a strong reference to.
    let data: Option<Retained<NSAppleEventDescriptor>> =
        unsafe { msg_send![&*event, paramDescriptorForKeyword: PROP_DATA] };
    data.is_some_and(|data| {
        // SAFETY: `enumCodeValue` returns an `OSType` (`u32`) and takes nothing.
        let code: u32 = unsafe { msg_send![&*data, enumCodeValue] };
        code == LAUNCHED_AS_LOGIN_ITEM
    })
}

/// A click on Cmdr's Dock tile with no window visible arrives as `Reopen`. With the window gone
/// in the background it comes back; without background mode there's always a window, and AppKit
/// brings it forward itself.
pub(crate) fn on_run_event(app: &AppHandle<Wry>, event: &RunEvent) {
    if let RunEvent::Reopen {
        has_visible_windows: false,
        ..
    } = event
        && crate::main_window_visibility::is_windowless()
    {
        crate::background::when_frontend_ready(app, crate::background::WhenReady::Show);
    }
}

pub(crate) fn tray_style() -> TrayStyle {
    TrayStyle {
        template_icon: true,
        menu_on_left_click: true,
        left_click_opens_window: false,
    }
}

pub(crate) fn forget_parked_reveals() {
    crate::reveal::delivery::forget_frontend();
}
