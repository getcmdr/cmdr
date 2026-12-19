//! Bringing the main window back.

use tauri::{AppHandle, Manager, WebviewWindow, WebviewWindowBuilder, Wry};

use super::LOG_TARGET;

/// Brings the main window forward, rebuilding it first when a background close destroyed it.
///
/// The rebuild is the window `tauri.conf.json` describes plus the per-window steps `setup`
/// runs for the first one (`setup_main_window`), and it's SHOWN in the same step: the config
/// creates it hidden for the frontend to show from `onMount`, but WebKit barely runs a hidden
/// window's page (a rebuilt one left hidden logged nothing for 45 s in the spike), so waiting
/// for the frontend would wait for nothing.
pub(crate) fn open_main_window(app: &AppHandle<Wry>) -> Result<WebviewWindow<Wry>, String> {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        if let Err(e) = window.set_focus() {
            log::warn!(target: LOG_TARGET, "couldn't bring the main window forward: {e}");
        }
        return Ok(window);
    }
    super::platform::enter_dock(app);
    let config = app
        .config()
        .app
        .windows
        .iter()
        .find(|window| window.label == "main")
        .cloned()
        .ok_or("tauri.conf.json describes no main window")?;
    let window = WebviewWindowBuilder::from_config(app, &config)
        .map_err(|e| e.to_string())?
        .build()
        .map_err(|e| e.to_string())?;
    setup_main_window(app, &window);
    if let Err(e) = window.show() {
        log::warn!(target: LOG_TARGET, "couldn't show the rebuilt main window: {e}");
    }
    let _ = window.set_focus();
    log::info!(target: LOG_TARGET, "rebuilt the main window");
    Ok(window)
}

/// The per-window steps the first main window gets in `setup`, for a rebuilt one: its saved
/// frame (track before restore, so restore's own move and resize come back to live handlers),
/// the startup show-fallback re-armed for this window, its OS title, and the OS-only steps.
fn setup_main_window(app: &AppHandle<Wry>, window: &WebviewWindow<Wry>) {
    crate::window_state::track(window);
    crate::window_state::restore(window);
    crate::main_window_show::arm_fallback(window.clone());
    crate::licensing::refresh_window_title(app);
    super::platform::prepare_rebuilt_window(app, window);
}
