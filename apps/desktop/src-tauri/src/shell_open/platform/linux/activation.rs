//! The desktop's leave to come forward. A launcher or a browser gives the process it starts a token,
//! and only a window that shows it may take the focus: always under Wayland, and as focus-stealing
//! prevention under X11. The second launch gets the token and the running Cmdr has the window, so
//! the token travels with the request. `DETAILS.md` § "Raising the window on Linux".

use gtk::prelude::GtkWindowExt as _;
use tauri::{AppHandle, Manager as _, Wry};

/// The token this process was started with.
///
/// ❗ Read from the environment the process STARTED with: GTK unsets `DESKTOP_STARTUP_ID` as it
/// opens the display, long before the hand-off.
pub(super) fn token_of_this_launch() -> Option<String> {
    token_in(&std::fs::read("/proc/self/environ").ok()?)
}

/// The token in a NUL-separated environment block: Wayland's, or else X11's.
fn token_in(environ: &[u8]) -> Option<String> {
    ["XDG_ACTIVATION_TOKEN=", "DESKTOP_STARTUP_ID="]
        .into_iter()
        .find_map(|name| {
            environ
                .split(|&byte| byte == 0)
                .find_map(|entry| entry.strip_prefix(name.as_bytes()))
                .filter(|value| !value.is_empty())
        })
        .and_then(|value| String::from_utf8(value.to_vec()).ok())
}

/// Gives the main window another launch's token. A shown window comes forward with it, and a hidden
/// one uses it when it shows. With no window (sent away in the background) there's nothing to give
/// it to, and the rebuilt one comes up as the desktop sees fit. Main thread only.
pub(super) fn pass_on(app: &AppHandle<Wry>, token: &str) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    match window.gtk_window() {
        Ok(window) => window.set_startup_id(token),
        Err(err) => log::warn!(target: "shell_open", "No GTK window to raise with a launch's token: {err}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wayland_token_wins_and_an_empty_one_doesnt_count() {
        let token = |environ: &str| token_in(environ.as_bytes());
        assert_eq!(
            token("A=1\0DESKTOP_STARTUP_ID=x11\0XDG_ACTIVATION_TOKEN=wayland\0").as_deref(),
            Some("wayland")
        );
        assert_eq!(
            token("XDG_ACTIVATION_TOKEN=\0DESKTOP_STARTUP_ID=x11_TIME1\0").as_deref(),
            Some("x11_TIME1")
        );
        assert_eq!(token("NOT_XDG_ACTIVATION_TOKEN=a\0PATH=/usr/bin\0"), None);
        assert_eq!(token(""), None);
    }
}
