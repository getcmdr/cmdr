//! Linux: a second launch, handed to the running Cmdr over a Unix socket in the data dir
//! (`socket.rs`), with the desktop's leave to come forward (`activation.rs`). The desktop entry
//! starts one for a click on the icon and for a `cmdr://` link. No file-manager verb or launcher
//! action points at Cmdr, so nothing sends a path or a task.

mod activation;
mod socket;

use tauri::{AppHandle, Runtime, Wry};

use super::handoff;
use super::request::{ShellRequest, request_from_args};
use super::wire::Launch;

pub(crate) fn hand_off<R: Runtime>(app: &AppHandle<R>) -> bool {
    let Ok(data_dir) = crate::config::resolved_app_data_dir(app) else {
        return false;
    };
    let activation_token = activation::token_of_this_launch();
    handoff::hand_over(&request_from_args(std::env::args_os()), |request| {
        let launch = Launch {
            request: request.clone(),
            activation_token: activation_token.clone(),
        };
        socket::send(&data_dir, &launch)
    })
}

/// Opens the socket, then acts on this process's own link. Any other launch only wants the window,
/// which shows itself once it's ready.
pub(crate) fn start(app: &AppHandle<Wry>) {
    match crate::config::resolved_app_data_dir(app) {
        Ok(data_dir) => socket::serve(app.clone(), &data_dir),
        Err(err) => log::warn!(target: "shell_open", "No data dir, so later launches won't reach this Cmdr: {err}"),
    }
    if let ShellRequest::Link { link } = request_from_args(std::env::args_os()) {
        crate::settings_link::open_settings_link(app, &link);
    }
}

/// Acts on a launch another process handed over. On the main thread as one step, so the window has
/// the launch's token before it's raised.
fn dispatch(app: &AppHandle<Wry>, launch: Launch) {
    let handle = app.clone();
    let queued = app.run_on_main_thread(move || {
        // Cmdr runs already, and this launch wanted no window.
        if launch.request == ShellRequest::Background {
            return;
        }
        if let Some(token) = &launch.activation_token {
            activation::pass_on(&handle, token);
        }
        let is_link = matches!(launch.request, ShellRequest::Link { .. });
        log::info!(
            target: "shell_open",
            "Took over a launch ({}, {})",
            if is_link { "a settings link" } else { "only the window" },
            if launch.activation_token.is_some() { "with an activation token" } else { "no activation token" }
        );
        if let ShellRequest::Link { link } = &launch.request {
            crate::settings_link::open_settings_link(&handle, link);
        } else if let Err(err) = crate::background::open_main_window(&handle) {
            log::warn!(target: "shell_open", "Couldn't open the main window for a launch: {err}");
        }
    });
    if let Err(err) = queued {
        log::warn!(target: "shell_open", "Couldn't act on a launch: {err}");
    }
}

/// Takes no more launches, and removes the socket while the instance lock still keeps the next Cmdr
/// from opening its own there.
pub(crate) fn stop_answering() {
    handoff::stop_answering();
    socket::remove();
}

#[expect(dead_code, reason = "the reveal drain that calls it is a macOS and Windows command")]
pub(crate) fn drain_pending_task(_app: &AppHandle<Wry>) {}

pub(crate) fn refresh_jump_list() {}

pub(crate) fn clear_jump_list() {}
