//! Windows: the Explorer verb's, the jump list's, and a settings link's launches, handed to the
//! running Cmdr. This file is the glue startup, the drain, the menu rebuild, and exit call;
//! `jump_list.rs` and `native.rs` are pure (every host tests them), `pipe.rs` and `taskbar.rs`
//! talk to Windows. What Linux shares is one level up.

mod jump_list;
mod native;
mod pipe;
mod taskbar;

use std::sync::Mutex;

use tauri::{AppHandle, Runtime, Wry};
use tauri_specta::Event as _;

use crate::background::WhenReady;
use crate::ignore_poison::IgnorePoison;
use crate::reveal::delivery::{RevealOrigin, RevealRequest, park_requests, take_requests};
use cmdr_tools::GoToTarget;

use native::reveal_paths;

use super::handoff;
// `self`: `jump_list.rs` names it through this module, as it does through `platform` elsewhere.
use super::request::{self, JumpTask, ShellRequest, request_from_args};

/// The app is exiting: take no more launches.
pub(crate) use super::handoff::stop_answering;

/// A task that arrived before the main window listened, and whether it listens yet. One
/// lock for both, so a task can't slip between the check and the park.
static TASKS: Mutex<TaskPark> = Mutex::new(TaskPark {
    frontend_ready: false,
    parked: None,
});

struct TaskPark {
    frontend_ready: bool,
    /// The latest only: two clicks on a task before the window is up mean it once.
    parked: Option<JumpTask>,
}

/// The pipe on this app's data dir, the instance lock's own unit (`native::pipe_name`). No data
/// dir, no pipe: such a Cmdr runs without a lock either.
pub(crate) fn hand_off<R: Runtime>(app: &AppHandle<R>) -> bool {
    let Ok(data_dir) = crate::config::resolved_app_data_dir(app) else {
        return false;
    };
    let name = native::pipe_name(&data_dir);
    handoff::hand_over(&request_from_args(std::env::args_os()), |request| {
        pipe::send(&name, &request.clone().into())
    })
}

/// Opens the pipe, then dispatches this process's own request as a cold launch.
pub(crate) fn start(app: &AppHandle<Wry>) {
    match crate::config::resolved_app_data_dir(app) {
        Ok(data_dir) => pipe::serve(app.clone(), native::pipe_name(&data_dir)),
        Err(err) => log::warn!(target: "shell_open", "No data dir, so later launches won't reach this Cmdr: {err}"),
    }
    match request_from_args(std::env::args_os()) {
        // A cold launch's window shows itself once it's ready; raising it now would show it early.
        ShellRequest::Raise | ShellRequest::Background => {}
        request => dispatch(app, request, Arrival::ColdLaunch),
    }
}

/// How a request reached this process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arrival {
    /// This process's own command line, before the window exists for the person.
    ColdLaunch,
    /// Another launch, over the pipe.
    HandedOff,
}

/// Act on one request.
fn dispatch(app: &AppHandle<Wry>, request: ShellRequest, arrival: Arrival) {
    match request {
        ShellRequest::Open { paths } => {
            let (paths, refused) = reveal_paths(&paths);
            if refused > 0 {
                log::warn!(target: "shell_open", "Left out {refused} path(s) that aren't absolute Windows paths");
            }
            log::info!(target: "shell_open", "Open in Cmdr: {} path(s), {arrival:?}", paths.len());
            if paths.is_empty() {
                if arrival == Arrival::HandedOff {
                    open_main_window(app);
                }
                return;
            }
            // Like macOS's "Open in Cmdr": the focused pane, each folder in a new tab.
            let requests = vec![RevealRequest {
                paths,
                target: GoToTarget::FOCUSED,
                origin: RevealOrigin::OpenInCmdr,
            }];
            match arrival {
                Arrival::ColdLaunch => park_requests(app, requests),
                Arrival::HandedOff => take_requests(app, requests),
            }
        }
        ShellRequest::Task { task } => {
            log::info!(target: "shell_open", "Jump list task {task:?}, {arrival:?}");
            if crate::main_window_visibility::is_windowless() {
                // No window hears it: rebuild one, and run the task once it listens.
                crate::background::when_frontend_ready(app, WhenReady::Command(task.command_id()));
                return;
            }
            if arrival == Arrival::HandedOff {
                open_main_window(app);
            }
            let ready = {
                let mut park = TASKS.lock_ignore_poison();
                if !park.frontend_ready {
                    park.parked = Some(task);
                }
                park.frontend_ready
            };
            if ready {
                run_task(app, task);
            }
        }
        // The door parses, parks, and raises by itself, a cold launch included.
        ShellRequest::Link { link } => crate::settings_link::open_settings_link(app, &link),
        // Cmdr runs already, and this launch wanted no window.
        ShellRequest::Background => {}
        ShellRequest::Raise => open_main_window(app),
    }
}

/// Brings the window forward, rebuilding it when a background close sent it away.
fn open_main_window(app: &AppHandle<Wry>) {
    if let Err(err) = crate::background::open_main_window(app) {
        log::warn!(target: "shell_open", "Couldn't open the main window for a launch: {err}");
    }
}

/// The main window listens now: run a parked task, and run later ones straight away. Called
/// from the reveal drain, which the window calls once its listeners are up.
pub(crate) fn drain_pending_task(app: &AppHandle<Wry>) {
    let parked = {
        let mut park = TASKS.lock_ignore_poison();
        park.frontend_ready = true;
        park.parked.take()
    };
    if let Some(task) = parked {
        run_task(app, task);
    }
}

fn run_task(app: &AppHandle<Wry>, task: JumpTask) {
    if let Err(err) =
        crate::window_events::ExecuteCommand::new(task.command_id(), crate::window_events::CommandRoad::Dock)
            .emit_to(app, "main")
    {
        log::warn!(target: "shell_open", "Couldn't run the jump list task {task:?}: {err}");
    }
}

/// One refresh at a time, so two in a row can't interleave their `BeginList` / `CommitList`.
/// Holds whether "Delete all Cmdr data" cleared the list: from then on, refreshes draw nothing.
static JUMP_LIST_TURN: Mutex<JumpListState> = Mutex::new(JumpListState { cleared: false });

struct JumpListState {
    cleared: bool,
}

/// How long the wipe waits for the shell to drop the list; it answers in milliseconds.
const CLEAR_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

/// Redraws the jump list from the recents and the current language. Call after the recents
/// load, after each change to them, and on a language change. Runs on a thread of its own
/// (COM wants a fresh single-threaded apartment), so callers never wait on the shell.
pub(crate) fn refresh_jump_list() {
    let recents: Vec<String> = crate::go_to_path::history::RECENT_PATHS
        .entries(None)
        .into_iter()
        .map(|entry| entry.path)
        .collect();
    let list = jump_list::build(&recents, &crate::intl::menu_t);
    let spawned = std::thread::Builder::new().name("jump-list".into()).spawn(move || {
        let turn = JUMP_LIST_TURN.lock_ignore_poison();
        if turn.cleared {
            return;
        }
        match cmdr_os_shell::platform::windows::apartment::in_apartment(|| taskbar::apply(&list)) {
            Ok(Ok(())) => log::debug!(target: "shell_open", "Jump list drawn: {} recent path(s)", list.recent.len()),
            Ok(Err(err)) => log::warn!(target: "shell_open", "Couldn't draw the jump list: {err}"),
            Err(hresult) => log::warn!(target: "shell_open", "No COM apartment for the jump list: {hresult:#010x}"),
        }
    });
    if let Err(err) = spawned {
        log::warn!(target: "shell_open", "Couldn't start the jump list thread: {err}");
    }
}

/// Empties the jump list and marks it cleared under the refresh turn, so a refresh queued
/// behind it, or started after, can't put the recent paths back before the app quits. Waits
/// up to `CLEAR_DEADLINE`, on a thread of its own for the fresh single-threaded apartment.
pub(crate) fn clear_jump_list() {
    let (done, finished) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("jump-list-clear".into())
        .spawn(move || {
            let mut turn = JUMP_LIST_TURN.lock_ignore_poison();
            turn.cleared = true;
            match cmdr_os_shell::platform::windows::apartment::in_apartment(taskbar::clear) {
                Ok(Ok(())) => log::info!(target: "shell_open", "Jump list cleared"),
                Ok(Err(err)) => log::warn!(target: "shell_open", "Couldn't clear the jump list: {err}"),
                Err(hresult) => {
                    log::warn!(target: "shell_open", "No COM apartment to clear the jump list: {hresult:#010x}")
                }
            }
            let _ = done.send(());
        });
    match spawned {
        Ok(_) => {
            if finished.recv_timeout(CLEAR_DEADLINE).is_err() {
                log::warn!(target: "shell_open", "The shell took too long to clear the jump list");
            }
        }
        Err(err) => log::warn!(target: "shell_open", "Couldn't start the jump list clear: {err}"),
    }
}
