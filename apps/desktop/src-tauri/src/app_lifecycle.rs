//! What the app does as its windows and its process come and go.
//!
//! Two handlers, both wired into the Tauri builder from `lib.rs`: `on_window_event`
//! for per-window signals (focus, close, destroy) and `on_run_event` for
//! process-level ones (ready, exit requested, exit). `lib.rs` names them; the
//! decisions live here.
//!
//! The quit path deliberately runs through `quit::request_quit` in BOTH handlers:
//! closing the main window and quitting the process are separate signals that
//! reach the same gate, and either can be held while work is in flight. See
//! `quit/CLAUDE.md`.

mod platform;

use tauri::{AppHandle, Manager, Window, Wry};

use crate::downloads;
use crate::{
    ai, background, child_window_lifecycle, crash_reporter, data_wipe, file_viewer, mcp, quit, search, security_log,
    window_state,
};
#[cfg(target_os = "macos")]
use crate::{dock, drag_image_detection, mtp, reveal};

/// Stop the services that outlive a window: the local LLM, the MCP server, mDNS, the
/// mount watchers, and the theme file watch.
///
/// Reached from three places (main window closed, main window destroyed, process
/// exiting), because none of them implies the others fire: a `CloseRequested` the
/// gate waves through never becomes a `Destroyed` on some platforms, and an
/// `AppHandle::exit` skips the window events entirely. Every one of these calls is
/// idempotent, so overlapping paths cost nothing.
///
/// ❌ Never on a background close: the window goes and these keep serving (MCP above all),
/// which is the whole point of background mode (`background/`).
fn stop_background_services() {
    #[cfg(test)]
    crate::test_support::note_effect("services stopped");
    ai::manager::shutdown();
    mcp::stop_mcp_server();
    cmdr_network::discovery_gate::shut_down();
    cmdr_drives::stop_volume_watcher();
    crate::themes::stop_watching();
}

/// Quits Cmdr the way closing the main window does: ask the quit gate; while it holds, do
/// nothing more (the caller keeps the window open for the prompt); else stop the background
/// services and exit. The main window's `CloseRequested` and the `quit_app` command (Quit off
/// macOS, where no app menu owns it) both call this, so there's one way out past the gate.
pub(crate) fn quit_through_gate<R: tauri::Runtime>(app: &AppHandle<R>) -> quit::QuitOutcome {
    quit::quit_unless_held(app, stop_background_services)
}

/// Cmdr's own Quit command (the palette, the File menu, a key the user bound), where no app menu
/// owns Quit (Windows and Linux). The same path closing the main window takes
/// (`app_lifecycle::quit_through_gate`): with work in flight the gate asks, else the app exits.
/// macOS never calls it: AppKit's Quit item reaches the gate through [`on_os_quit`].
#[tauri::command]
#[specta::specta]
pub fn quit_app(app: AppHandle) {
    // The outcome isn't the caller's to act on: a held quit is the gate's to finish (it shows the
    // prompt and exits on the answer or its deadline), and a proceeding one ends the process.
    let _ = quit_through_gate(&app);
}

/// macOS wants Cmdr to quit: ⌘Q, the app menu, the Dock, an Apple event, or (`ends_session`) a logout,
/// restart, or shutdown. ❗ None of these is an `ExitRequested`; a "now" goes straight to `RunEvent::Exit`.
fn on_os_quit(app: &AppHandle, ends_session: bool) -> quit::OsQuitAnswer {
    crash_reporter::note_app_still_running();
    let gate = quit::gate();
    if !crate::main_window_visibility::is_windowless() || gate.is_quitting() || !quit::would_hold(app) {
        let answer = gate.answer_os(quit::TauriQuitHost::new(app.clone()), ends_session);
        // The question is in the main window, which may be minimized, hidden, or behind a viewer or
        // another app. Unseen, it would count down and stop the work.
        if gate.is_asking()
            && let Err(e) = background::open_main_window(app)
        {
            log::warn!(target: "quit", "couldn't bring the question forward: {e}");
        }
        return answer;
    }
    // In background mode the question needs the window back first, like the menu bar item's Quit.
    // One that never comes doesn't swallow the quit: `when_frontend_ready` asks without it then.
    if ends_session {
        gate.hold_session_end();
    }
    background::when_frontend_ready(app, background::WhenReady::Quit);
    match ends_session {
        true => quit::OsQuitAnswer::Later,
        false => quit::OsQuitAnswer::NotNow,
    }
}

/// Per-window signals: focus re-checks the FDA gate, closing the main window quits
/// the app through the quit gate, closing a child window runs its animated, WebKit-safe
/// close, a viewer's move or resize records the shared viewer frame, and a destroyed viewer
/// window frees its session.
pub fn on_window_event(window: &Window, event: &tauri::WindowEvent) {
    // Main-window focus re-checks the FDA gate so the Downloads
    // watcher starts/stops on transitions. Covers the "user
    // toggled FDA in System Settings, came back to Cmdr" path
    // without polling. Idempotent when nothing changed, and instant: the
    // watcher arms on its own thread (#1538).
    if let tauri::WindowEvent::Focused(true) = event
        && window.label() == "main"
    {
        downloads::refresh_runtime(window.app_handle());
        // Re-evaluate the global-shortcut registration too: if FDA
        // flipped between blur and focus, register/unregister to
        // match. Idempotent when nothing changed.
        downloads::refresh_global_go_to_latest_shortcut(window.app_handle());
        // The first provider ever makes the folder this watches, and setting one up ends back here.
        crate::volume_broadcast::keep_watching_cloud_drives();
        // A click on a notification about an edited server file ends here.
        if let Some(editing) = crate::remote_edit::RemoteEditing::of(window.app_handle()) {
            editing.main_window_focused(window.app_handle());
        }
        // The theme watcher may have missed events while the Mac slept: one stat says.
        crate::themes::on_app_focused();
    }
    // Background mode takes the main window's close first: the window goes, the process stays,
    // and the quit gate never hears of it (`background/`).
    if let tauri::WindowEvent::CloseRequested { api, .. } = event
        && window.label() == "main"
        && background::on_main_close_requested(window.app_handle())
    {
        api.prevent_close();
        return;
    }
    // Closing the main window quits the whole app (settings, debug, and
    // viewer windows included) — but only once the quit gate says so.
    // With work in flight the gate holds the exit, asks the user, and
    // runs its own countdown; the window must STAY OPEN for that, or
    // the dialog it's about to show goes with it. Nothing is torn down
    // on this path until the gate has waved the quit through, so a
    // "Keep working" leaves AI, MCP, and mDNS running. See `quit/`.
    if let tauri::WindowEvent::CloseRequested { api, .. } = event
        && window.label() == "main"
        && quit_through_gate(window.app_handle()).is_held()
    {
        api.prevent_close();
    }
    // Every other close of a child window (the red button, ⌘W, the Window menu, a `close()` from
    // Rust or JS, MCP included) goes through the same slide-out, hide, and deferred destroy as
    // Escape. The default close would destroy the webview at once, which is the WebKit teardown
    // race `child_window_lifecycle` exists to avoid. Its final `destroy()` emits no new
    // `CloseRequested`, so this can't loop.
    if let tauri::WindowEvent::CloseRequested { api, .. } = event
        && child_window_lifecycle::is_child_window(window.label())
    {
        api.prevent_close();
        child_window_lifecycle::close(window.app_handle(), window.label());
    }
    // The app went light or dark: a theme's native fills follow the new mode.
    if let tauri::WindowEvent::ThemeChanged(_) = event
        && window.label() == "main"
    {
        crate::themes::on_scheme_changed(window.app_handle());
    }
    // A viewer's frame persists across launches, shared by every viewer (#1604).
    if let tauri::WindowEvent::Moved(_) | tauri::WindowEvent::Resized(_) = event
        && crate::child_window_state::is_viewer_label(window.label())
    {
        crate::child_window_state::record_viewer_frame(window);
    }
    if let tauri::WindowEvent::Destroyed = event {
        on_window_destroyed(window.app_handle(), window.label());
    }
}

/// This module's part of a background close: what the window held in the modules `background`
/// doesn't know. `background::on_main_destroyed` runs it at its place in the order.
fn forget_window<R: tauri::Runtime>(app: &AppHandle<R>) {
    cmdr_tools::ask::window_reloaded(app);
    platform::forget_parked_reveals();
    search::cancel_all_live_runs();
}

/// What goes with a destroyed window. ❗ The order and the thread are fixed: everything runs on the
/// event loop's thread, each step over before the next (`app_lifecycle_test.rs`).
fn on_window_destroyed<R: tauri::Runtime>(app: &AppHandle<R>, label: &str) {
    if child_window_lifecycle::is_child_window(label) {
        child_window_lifecycle::forget(label);
    }
    // The main window destroyed: a background close keeps every service and lets go of what the
    // window held; any other destroy is a quit, which stops the services too.
    if label == "main" {
        if !background::on_main_destroyed(app, forget_window) {
            stop_background_services();
        }
        // The Synchronize folders dialog lives in the main window; its sessions go with it.
        crate::sync::app::app_sync().close_all();
    }
    // Free a viewer session when its window is destroyed. Closing a viewer
    // via the titlebar X never fires the FE `viewer_close` IPC (that only
    // runs from the in-app close path), so without this the `ViewerSession`
    // (backend, line index, watcher thread) leaked until app quit.
    // `close_session_for_window` is idempotent: if the FE already closed the
    // session via IPC, the lookup is a no-op.
    // A compare window's compare goes the same way (`close_session` frees both sides' temps).
    if label.starts_with("viewer-") || label.starts_with("compare-") {
        file_viewer::app_viewer().close_session_for_window(label);
        if let Some(stepping) = app.try_state::<file_viewer::ViewerStepping>() {
            stepping.forget(label);
        }
    }
}

/// Process-level signals: the first webview being ready, a reveal arriving from another
/// app, a quit being requested, and the process actually going away.
pub fn on_run_event(app: &AppHandle<Wry>, event: tauri::RunEvent) {
    match event {
        tauri::RunEvent::Ready => {
            // Install drag image detection swizzle. Needs a live webview to
            // discover wry's ObjC class, so it runs at Ready (not setup).
            #[cfg(target_os = "macos")]
            drag_image_detection::install(app.clone());
            // Teach the app delegate to answer `applicationDockMenu:`. Ready, because
            // tao has installed the delegate by then and AppKit only asks for the menu
            // on a right-click, so the timing is generous either way.
            #[cfg(target_os = "macos")]
            dock::menu::install(app.clone());
            quit::answer_the_os_with(app, on_os_quit);
        }
        // Another app asked the OS to show a file, and the OS picked us
        // (`NSFileViewer`, see `reveal/`). It arrives as an open-documents
        // Apple Event, which AppKit hands to `application:openURLs:` and
        // Tauri surfaces here — cold launch and already-running alike, so
        // there is no argv path to cover. ⚠️ On a cold launch this fires
        // BEFORE `setup`, so the arm must not reach for managed state or the
        // logger. macOS only: no other platform emits this variant.
        #[cfg(target_os = "macos")]
        tauri::RunEvent::Opened { urls } => {
            reveal::delivery::on_urls_opened(app, urls);
        }
        // Every `AppHandle::exit` in the app lands here. ⌘Q, the app
        // menu, the Dock, and a logout don't: AppKit asks `on_os_quit`.
        // With non-instant work in flight the gate holds the
        // exit and takes the decision over (dialog + its own
        // countdown); with nothing running this is a pass-through and
        // the app quits exactly as it always did.
        //
        // A `restart()` carries `RESTART_EXIT_CODE`, for which Tauri
        // ignores `prevent_exit` outright — asking there would show a
        // dialog nobody could answer, so the gate never sees it.
        tauri::RunEvent::ExitRequested { ref api, code, .. } => {
            // An app alive enough to be asked to quit outlived any panic it wrote a crash
            // file about, so the next launch must not open with "Cmdr quit unexpectedly".
            // Free unless this session actually panicked. `crash_reporter/survival.rs`.
            crash_reporter::note_app_still_running();
            // The last window going away (no exit code) while background mode keeps Cmdr
            // running: not a quit at all, so the gate never sees it.
            if background::keeps_process(code) {
                api.prevent_exit();
                return;
            }
            if code != Some(tauri::RESTART_EXIT_CODE) && (quit::request_quit(app).is_held() || quit::let_session_end())
            {
                api.prevent_exit();
            }
        }
        tauri::RunEvent::Exit => {
            // Take no more launches (`shell_open/`): Tauri's restart starts the next
            // Cmdr before this one is gone, and it must become the Cmdr, not hand off to this one.
            crate::shell_open::stop_answering();

            // Flush window geometry synchronously: the debounced writer
            // may have a pending change the process won't outlive. Not after
            // "Delete all Cmdr data": that would write a fresh state back.
            if !data_wipe::has_wiped() {
                window_state::save_on_exit(app);
                crate::child_window_state::save_on_exit(app);
            }

            // Stop any live search walk. Coverage stays honest either way
            // (a directory is marked listed only once its rows are
            // written, so a walk cut off mid-flight claims nothing it
            // didn't read), but a walk reading a disk for a window that
            // no longer exists is work nobody asked for.
            search::cancel_all_live_runs();

            // A visit is written on a background thread the process won't wait for. Not after
            // "Delete all Cmdr data", which took those files on purpose.
            if !data_wipe::has_wiped() {
                crate::visits_host::save_on_exit();
            }

            // Stop every "Tell me about this" card's gathering. Its pool threads are
            // detached; this keeps a queued job from starting a read nobody will see.
            crate::about::cancel_all();

            // Put the person's F-key mode back before the process goes. If this runs out of
            // time, the guard restores once we're gone (`fkey_mode/guard.rs`).
            crate::fkey_mode::restore_on_exit();

            // Restore ptpcamerad before exit so we don't leave the system
            // with the daemon disabled after Cmdr closes
            #[cfg(target_os = "macos")]
            if let Err(e) = mtp::macos_workaround::restore_ptpcamerad() {
                log::warn!("Failed to restore ptpcamerad on exit: {}", e);
            }

            // The kept copies (F3's and Quick Look's) go with the app, the one the panel shows
            // included; a crash leaves them to the viewer's startup reaper.
            crate::quick_look::platform::release_shown_copy(app);
            file_viewer::copy_cache::forget_all();

            stop_background_services();

            // What the quit cut off was stopped on purpose, so the next start says nothing of it.
            // After a wipe there's no log to write.
            if !data_wipe::has_wiped() {
                crate::operation_log_host::on_exit();
            }

            // An update hand-off `on_exit` runs below notes itself while the log still writes.
            quit::relaunch::before_flush(app);

            // Ends the open rejection episodes so their counts land, then waits briefly for the
            // file. After a wipe the writer writes nothing.
            security_log::on_exit();

            // Last, after the plugins' own Exit handlers (Tauri runs those first, and the store
            // plugin saves every open store there): remove what shutdown wrote back after a wipe.
            data_wipe::on_exit();

            // After every flush: a Restart's waiter opens the app again once this process is
            // gone, or (off macOS, with an update staged) the installer runs and reopens it. A
            // no-op unless `quit::relaunch::relaunch` armed it.
            quit::relaunch::on_exit(app);
        }
        // The run events only some OS sends (macOS: a Dock click with no window): background
        // mode answers them through its own seam (`background/platform/`).
        other => background::on_run_event(app, &other),
    }
}

#[cfg(test)]
#[path = "app_lifecycle_test.rs"]
mod tests;
