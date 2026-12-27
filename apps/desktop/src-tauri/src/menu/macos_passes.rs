//! What the rest of the app asks of AppKit for the installed macOS menu bar: the passes that fix it
//! up, directly on the main thread or through a `*_from_command` hop from a Tauri command's thread,
//! and the selector an Edit row sends down the responder chain. The passes' own work is in
//! `macos_appkit.rs` and `display_accelerators.rs`.

use tauri::{AppHandle, Manager, Runtime};

use super::MenuState;
use super::native_edit::NativeEditSelector;

/// Removes macOS system-injected items from the Edit menu and registers the Help menu.
///
/// macOS AppKit automatically injects Writing Tools, AutoFill, Start Dictation, and Emoji & Symbols
/// into any menu it takes for an Edit menu. It also only shows the Help menu search field when a
/// menu is registered via `NSApplication.setHelpMenu:`. Both of these happen at the AppKit level
/// regardless of how the menu is constructed, so we fix them post-construction via native API
/// calls. Acts on whichever menu bar is installed (`app.menu()`), finding both menus by ID.
pub fn cleanup_macos_menus<R: Runtime>(app: &AppHandle<R>) {
    super::macos_appkit::cleanup_macos_menus(app);
}

/// Runs [`cleanup_macos_menus`] on the main thread, for callers running on a Tauri command thread.
///
/// `cleanup_macos_menus` (and `set_macos_menu_icons`) touch AppKit and must run on the main thread.
/// At startup `lib.rs` already runs in the `setup` hook on the main thread, so it calls them
/// directly; Tauri command handlers run on a worker thread, so they hop via `run_on_main_thread`.
/// Fire-and-forget: the cleanup is a UI tidy-up, so a failed hop only leaves the OS-injected Edit
/// items in place, never a broken state.
pub fn cleanup_macos_menus_from_command<R: Runtime>(app: &AppHandle<R>) {
    let handle = app.clone();
    if let Err(e) = app.run_on_main_thread(move || cleanup_macos_menus(&handle)) {
        log::warn!(target: "menu", "Failed to dispatch macOS menu cleanup to the main thread: {e}");
    }
}

/// Sets SF Symbol icons on menu items post-construction via native AppKit API.
///
/// Tauri's menu API doesn't support SF Symbols, so we walk the NSMenu hierarchy after
/// construction and call `NSImage(systemSymbolName:accessibilityDescription:)` + `setImage:`
/// on each item. Which item gets which symbol is keyed by menu item ID; the ID is resolved to the
/// item's current title only to find it on the AppKit side, which knows no other index.
pub fn set_macos_menu_icons<R: Runtime>(app: &AppHandle<R>) {
    super::macos_appkit::set_macos_menu_icons(app);
}

/// Runs [`set_macos_menu_icons`] on the main thread, for callers running on a Tauri command thread.
///
/// Same fire-and-forget contract as [`cleanup_macos_menus_from_command`]: a failed hop costs icons,
/// never correctness.
pub fn set_macos_menu_icons_from_command<R: Runtime>(app: &AppHandle<R>) {
    let handle = app.clone();
    if let Err(e) = app.run_on_main_thread(move || set_macos_menu_icons(&handle)) {
        log::warn!(target: "menu", "Failed to dispatch macOS menu icons to the main thread: {e}");
    }
}

/// Draws the display-only accelerators on the installed menu bar, post-construction via AppKit.
///
/// The counterpart of [`set_macos_menu_icons`] for the shortcuts a menu item can only SHOW
/// (`menu_spec::ItemSpec::display_accelerator`), and it has to run everywhere that one does:
/// neither an attributed title nor an image survives a fresh `NSMenuItem`.
pub fn set_display_accelerators<R: Runtime>(app: &AppHandle<R>, menu_state: &MenuState<R>) {
    super::display_accelerators::set_display_accelerators(app, menu_state);
}

/// Runs [`set_display_accelerators`] on the main thread, for callers on a Tauri command thread.
///
/// Same fire-and-forget contract as [`set_macos_menu_icons_from_command`]: a failed hop costs a
/// glyph until the next menu-bar swap, never correctness. Reads `MenuState` inside the hop, which
/// is safe because every caller of this variant runs long after `app.manage`.
pub fn set_display_accelerators_from_command<R: Runtime>(app: &AppHandle<R>) {
    let handle = app.clone();
    let dispatched = app.run_on_main_thread(move || {
        let menu_state = handle.state::<MenuState<R>>();
        set_display_accelerators(&handle, &menu_state);
    });
    if let Err(e) = dispatched {
        log::warn!(target: "menu", "Failed to dispatch the menu bar's display accelerators to the main thread: {e}");
    }
}

/// Sends `selector` to the key window's first responder, exactly like a Predefined menu item.
pub(crate) fn send_native_edit_selector(selector: NativeEditSelector) {
    use objc2::sel;
    use objc2_app_kit::NSApplication;

    let selector = match selector {
        NativeEditSelector::Undo => sel!(undo:),
        NativeEditSelector::Cut => sel!(cut:),
        NativeEditSelector::Copy => sel!(copy:),
        NativeEditSelector::Paste => sel!(paste:),
        NativeEditSelector::SelectAll => sel!(selectAll:),
    };

    let mtm = objc2::MainThreadMarker::new().expect("send_native_edit_selector must be called from the main thread");
    let ns_app = NSApplication::sharedApplication(mtm);

    // sendAction:to:from: with nil `to` sends to the first responder, exactly like
    // PredefinedMenuItems do internally. This lets WKWebView handle text clipboard natively.
    // SAFETY: `ns_app` is the live `sharedApplication` singleton; `sendAction:to:from:` takes
    // `(SEL, id, id)` — `selector` is one of the responder-chain editing selectors matched above, and
    // both `to`/`from` are nil (routes to the first responder). Returns `BOOL`, decoded as `bool`. On
    // the main thread (the `MainThreadMarker` above asserts it), as AppKit requires.
    unsafe {
        let _: bool = objc2::msg_send![
            &ns_app,
            sendAction: selector,
            to: std::ptr::null::<objc2::runtime::AnyObject>(),
            from: std::ptr::null::<objc2::runtime::AnyObject>(),
        ];
    }
}
