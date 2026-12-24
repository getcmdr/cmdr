//! Whether anyone can see the main window, as its webview reports it.
//!
//! The frontend pushes `document.visibilityState` through [`set_main_window_visible`] on load and on
//! every `visibilitychange`. That's WebKit's own answer, so it covers every way a window stops being
//! seen: minimized, the app hidden, another Space, or fully covered by other windows (macOS window
//! occlusion). The backend's idle work that exists only to redraw the main window (the disk-space
//! stream, listing size refreshes) holds while it's hidden and catches up on the edge back.
//!
//! Starts as visible, so a frontend that never reports leaves everything running as if it were.
//!
//! It also holds whether there's a window that can act at all ([`is_windowless`]), which
//! `background/` sets.

use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::watch;

static VISIBLE: LazyLock<watch::Sender<bool>> = LazyLock::new(|| watch::Sender::new(true));

/// True from the moment a background close starts until a rebuilt main window's frontend says
/// it's ready: no main window, or one that can't act yet. Tools and pending clicks read it.
static WINDOWLESS: AtomicBool = AtomicBool::new(false);

/// Whether the main window is visible right now.
pub(crate) fn is_visible() -> bool {
    *VISIBLE.borrow()
}

/// A receiver that wakes on every change, for work that catches up the moment the window shows.
pub(crate) fn subscribe() -> watch::Receiver<bool> {
    VISIBLE.subscribe()
}

/// Records the main window's visibility. A repeat of the current value wakes nobody.
pub(crate) fn set_visible(visible: bool) {
    #[cfg(test)]
    crate::test_support::note_effect(if visible { "window visible" } else { "window hidden" });
    VISIBLE.send_if_modified(|current| {
        if *current == visible {
            return false;
        }
        *current = visible;
        true
    });
}

/// Whether Cmdr runs with no window that can act: none at all, or a rebuilt one whose frontend
/// isn't ready yet. With background mode off, only a launch `cmdr` woke for an agent sets it
/// (`background/launch.rs`).
pub(crate) fn is_windowless() -> bool {
    WINDOWLESS.load(Ordering::Acquire)
}

/// Records whether Cmdr runs with no window that can act.
pub(crate) fn set_windowless(windowless: bool) {
    WINDOWLESS.store(windowless, Ordering::Release);
}

/// Records that a window can act again, and answers whether none could until now.
pub(crate) fn take_windowless() -> bool {
    WINDOWLESS.swap(false, Ordering::AcqRel)
}

/// The main window's webview reports whether it's visible (`document.visibilityState`).
///
/// ❗ An E2E run always counts as visible: its windows open ordered to the back, where WebKit calls
/// them hidden, and the suite's contract is that ordering changes nothing a test observes
/// (`test/e2e-playwright/DETAILS.md`).
#[tauri::command]
#[specta::specta]
pub fn set_main_window_visible(visible: bool) {
    set_visible(visible || crate::test_mode::is_e2e_mode());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_visible_and_wakes_subscribers_only_on_a_real_change() {
        assert!(is_visible(), "a frontend that never reports leaves everything running");
        let mut rx = subscribe();

        set_visible(true);
        assert!(!rx.has_changed().expect("sender is static"), "a repeat wakes nobody");

        set_visible(false);
        assert!(rx.has_changed().expect("sender is static"));
        assert!(!*rx.borrow_and_update());
        assert!(!is_visible());

        set_visible(true);
        assert!(*rx.borrow_and_update());
    }
}
