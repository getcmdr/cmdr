//! macOS: AppKit's open panel, filtered to apps.

use std::path::PathBuf;

use objc2::rc::{Retained, autoreleasepool};
use objc2_foundation::{NSArray, NSString, NSURL};

use crate::file_system::open_rules::{RuleApp, platform::rule_app_at};

const LOG_TARGET: &str = "open_rules";

/// What the "Other…" panel says it picks an app for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OpenPanelFor {
    /// "…the selected files".
    Files,
    /// "…the selected items": a folder is among them.
    Items,
}

/// Shows a native `NSOpenPanel` filtered to `.app` bundles, returning the chosen
/// app's path or `None` if the user cancelled or macOS wouldn't make a panel (the second
/// recorded for `native_picker::take_reason`). `purpose` picks its message ("the selected
/// files" or "the selected items"). Must be called on the main thread.
pub(crate) fn pick_app_via_open_panel(purpose: OpenPanelFor) -> Option<PathBuf> {
    use objc2::{ClassType, msg_send};
    use objc2_app_kit::{NSModalResponse, NSModalResponseOK, NSOpenPanel};
    autoreleasepool(|_| {
        // Asserts the main thread, which `+openPanel` needs; the typed binding took it as a
        // parameter, and the raw send below doesn't.
        let _mtm = objc2::MainThreadMarker::new().expect("pick_app_via_open_panel must be called from the main thread");
        // ❌ Not `NSOpenPanel::openPanel(mtm)`: that binding panics when AppKit returns nil,
        // and it did in the wild (CRASH-6AUVK, 0.62.0 on macOS 27.0.1, after an update had
        // replaced the app bundle on disk under the running process). Nil reads as a cancel,
        // recorded so the caller can say a restart fixes it (`native_picker.rs`).
        // SAFETY: `+[NSOpenPanel openPanel]` takes no arguments and returns an autoreleased
        // `NSOpenPanel` or nil, which `Option<Retained<NSOpenPanel>>` models; we're on the
        // main thread (asserted above), as AppKit requires.
        let panel: Option<Retained<NSOpenPanel>> = unsafe { msg_send![NSOpenPanel::class(), openPanel] };
        let Some(panel) = panel else {
            log::warn!(target: "open_with", "macOS returned no open panel for \"Other…\", so nothing opens");
            crate::native_picker::note_panel_refused();
            return None;
        };
        let message_key = match purpose {
            OpenPanelFor::Files => "menu.context.openWithPanelMessageFiles",
            OpenPanelFor::Items => "menu.context.openWithPanelMessageItems",
        };
        panel.setTitle(Some(&NSString::from_str(&crate::intl::menu_t(
            "menu.context.openWithPanelTitle",
        ))));
        panel.setMessage(Some(&NSString::from_str(&crate::intl::menu_t(message_key))));
        panel.setCanChooseFiles(true);
        panel.setCanChooseDirectories(false);
        panel.setAllowsMultipleSelection(false);
        panel.setResolvesAliases(true);
        // Filter to app bundles. `setAllowedContentTypes:` is the modern
        // macOS 11+ API but adding it would pull in `objc2-uniform-type-identifiers`.
        // The legacy extension-based filter still works and avoids an extra crate.
        let exts = NSArray::from_retained_slice(&[NSString::from_str("app")]);
        #[allow(
            deprecated,
            reason = "setAllowedContentTypes needs objc2-uniform-type-identifiers; \
                      the legacy extension filter still works and avoids the extra crate"
        )]
        panel.setAllowedFileTypes(Some(&exts));
        // Default location: /Applications, like Finder's "Other..." picker.
        let apps_url = NSURL::fileURLWithPath(&NSString::from_str("/Applications"));
        panel.setDirectoryURL(Some(&apps_url));

        let response: NSModalResponse = panel.runModal();
        if response != NSModalResponseOK {
            return None;
        }
        let url = panel.URL()?;
        let path = url.path()?;
        Some(PathBuf::from(path.to_string()))
    })
}

/// `NSOpenPanel` is AppKit's, so it runs on the main thread, and this waits for it here.
pub(crate) fn pick_rule_app(app: &tauri::AppHandle) -> Option<RuleApp> {
    let (tx, rx) = std::sync::mpsc::channel();
    if let Err(e) = app.run_on_main_thread(move || {
        // Settings' rule editor picks an app for files of a type.
        let _ = tx.send(pick_app_via_open_panel(OpenPanelFor::Files));
    }) {
        log::warn!(target: LOG_TARGET, "Couldn't reach the main thread for the open panel: {e}");
        return None;
    }
    rx.recv().ok().flatten().map(|picked| rule_app_at(&picked))
}
