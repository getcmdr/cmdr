//! Background mode: with `behavior.keepRunningInBackground` on, closing the main window keeps
//! Cmdr running with no window, so transfers, the index, and agents carry on. A menu bar item
//! (a tray icon off macOS) says it's running and brings the window back.
//!
//! The window is DESTROYED on close, never hidden: hiding keeps WebKit's WebContent process at
//! its full size (about 300 MB) with its timers ticking, and destroying frees it within seconds
//! (`docs/notes/agent-access/no-window-cost.md`). Rebuilding takes about 1.5 s, and pane state is
//! persisted, so the person lands where they left off.
//!
//! The pieces:
//! - [`on_main_close_requested`]: the main window's close, before the quit gate ever sees it.
//! - [`on_main_destroyed`]: what goes with a frontend that went away whole (its listings, its
//!   dialogs, its questions). ❌ Never `stop_background_services`: that's the quit's job.
//! - [`closes_to_background`]: the mode on, or agents stored on (`agents.enabled`): either keeps
//!   Cmdr running with no window, and then the menu bar item is up ([`item_after_close`]).
//! - [`keeps_process`]: the last window going away doesn't end the process.
//! - [`open_main_window`] and [`when_frontend_ready`]: the one way back, and the one way to ask
//!   a window that may not exist yet to do something.
//! - `tray.rs`: the menu bar item. `login_item/`: start at login. `launch.rs`: a windowless
//!   launch.

pub(crate) mod commands;
pub(crate) mod launch;
pub(crate) mod login_item;
mod platform;
mod rows;
pub(crate) mod tray;
mod window;

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

use tauri::{AppHandle, Manager, Runtime, Wry};
use tauri_specta::Event as _;

use crate::ignore_poison::IgnorePoison;
use crate::main_window_visibility::{is_windowless, set_windowless, take_windowless};
use crate::quit::QuitOutcome;
use crate::window_events::{CommandRoad, ExecuteCommand};

pub(crate) use window::open_main_window;

const LOG_TARGET: &str = "background";

/// The setting that turns background mode on.
pub(crate) const SETTING_ENABLED: &str = "behavior.keepRunningInBackground";
/// The once-ever "Cmdr keeps running in the menu bar" sheet's flag. The frontend spends it when
/// the sheet goes up; Rust only reads it.
pub(crate) const SETTING_CLOSE_SHEET_SHOWN: &str = "behavior.backgroundCloseSheetShown";

/// How long the main window's frontend gets to say it put the first-close sheet up before the
/// window closes anyway. A wedged webview can't answer, and a close that does nothing is worse
/// than one that skips its explanation.
const CLOSE_SHEET_ACK_WAIT: Duration = Duration::from_secs(2);

/// How long a rebuilt window may take to ask about a quit, before the gate asks without one.
const WINDOW_TO_ASK_IN: Duration = Duration::from_secs(5);

/// Whether background mode is on, as `settings.json` last said (`follow_settings`).
static ENABLED: AtomicBool = AtomicBool::new(false);
/// Whether the person stored agents as on (`agents.enabled`, or what carries over from the older
/// switch), as `settings.json` last said and `set_agents_enabled` has moved it since.
static AGENTS: AtomicBool = AtomicBool::new(false);
/// Whether the first-close sheet has been shown, as `settings.json` last said.
static CLOSE_SHEET_SHOWN: AtomicBool = AtomicBool::new(false);
/// How many main windows a background close has sent away.
static SENT_AWAY: AtomicU32 = AtomicU32::new(0);
/// The first-close sheet is being asked about (the event went out, no answer yet).
static CLOSE_SHEET_ASKING: AtomicBool = AtomicBool::new(false);
/// The frontend said the first-close sheet is up, so the ack timer stands down.
static CLOSE_SHEET_ACKED: AtomicBool = AtomicBool::new(false);
/// What the menu bar item (or the Dock) asked a window to do before one was ready.
static PENDING: Mutex<Vec<WhenReady>> = Mutex::new(Vec::new());

/// The one way out past the quit gate, as the app hands it to [`init`]
/// (`app_lifecycle::quit_through_gate`). It answers what the gate decided.
pub(crate) type GatedQuit<R> = fn(&AppHandle<R>) -> QuitOutcome;

/// The [`GatedQuit`] in Tauri's managed state, from [`init`] on.
struct QuitRoad<R: Runtime>(GatedQuit<R>);

/// Quits through the gate: the menu bar item's Quit, the first-close sheet's, and the one that
/// waited for a window. All of them can only come after [`init`]; without it Cmdr keeps running,
/// ❌ never an ungated exit.
fn quit_through_gate<R: Runtime>(app: &AppHandle<R>) {
    let Some(road) = app.try_state::<QuitRoad<R>>() else {
        log::warn!(target: LOG_TARGET, "asked to quit before background mode was set up; ignoring");
        return;
    };
    let _held = (road.0)(app);
}

/// The settings background mode reads, from `settings.json`'s text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct BackgroundSettings {
    pub(crate) enabled: bool,
    pub(crate) close_sheet_shown: bool,
    /// `agents.enabled` as stored, if it is.
    agents: Option<bool>,
    /// `developer.mcpEnabled` as it carries over to agents: only before migration 12 ran, and only
    /// while `agents.enabled` is absent.
    legacy_http: Option<bool>,
}

impl BackgroundSettings {
    /// Whether agents can reach this Cmdr (`settings::agent_access::agents_enabled`, the rule the socket's
    /// own start follows): the stored switch, the old one carried over, or the build's default.
    pub(crate) fn agents_on(&self) -> bool {
        crate::settings::agent_access::agents_enabled(self.agents, self.legacy_http)
    }

    /// Whether the person stored agents as on (`settings::agent_access::agents_stored_on`): what keeps Cmdr
    /// running with the window closed. Never the debug default and never `CMDR_MCP_ENABLED`.
    pub(crate) fn agents_stored_on(&self) -> bool {
        crate::settings::agent_access::agents_stored_on_now(self.agents, self.legacy_http)
    }
}

/// Whether closing the main window sends it away and keeps Cmdr running: the mode is on, or agents are
/// stored on (`agents.enabled`, `agents_stored_on`), which needs Cmdr to stay. Never where the system can't
/// show the menu bar item (`platform::tray_available`): Cmdr would run with no way back in or out.
pub(crate) fn closes_to_background(mode_on: bool, agents_on: bool, tray_available: impl FnOnce() -> bool) -> bool {
    (mode_on || agents_on) && tray_available()
}

/// Reads the settings. For the mode's two flags only a real JSON `true` counts, so an absent key, a
/// hand-edited string, or an unreadable file read as off (the registry defaults).
pub(crate) fn parse_settings(contents: &str) -> BackgroundSettings {
    let stored = serde_json::from_str::<serde_json::Value>(contents).unwrap_or(serde_json::Value::Null);
    let flag = |key: &str| stored.get(key).and_then(serde_json::Value::as_bool) == Some(true);
    BackgroundSettings {
        enabled: flag(SETTING_ENABLED),
        close_sheet_shown: flag(SETTING_CLOSE_SHEET_SHOWN),
        agents: stored.get("agents.enabled").and_then(serde_json::Value::as_bool),
        legacy_http: crate::settings::agent_access::legacy_carry_over(
            stored.get("_schemaVersion").and_then(serde_json::Value::as_u64),
            stored.get("developer.mcpEnabled").and_then(serde_json::Value::as_bool),
        ),
    }
}

fn read_settings<R: Runtime>(app: &AppHandle<R>) -> BackgroundSettings {
    let Ok(data_dir) = crate::config::resolved_app_data_dir(app) else {
        return BackgroundSettings::default();
    };
    std::fs::read_to_string(data_dir.join("settings.json"))
        .map(|contents| parse_settings(&contents))
        .unwrap_or_default()
}

/// The person just moved the agent switch (`set_agents_enabled`), ahead of `settings.json` catching up, so a
/// close right after the click already keeps Cmdr running.
pub(crate) fn agents_switched(on: bool) {
    AGENTS.store(on, Ordering::Release);
}

/// What `settings.json` says about agents now, under the policy in force: whether they can reach
/// Cmdr, and whether the person stored them on (what keeps Cmdr running on close).
pub(crate) fn agents_from_settings<R: Runtime>(app: &AppHandle<R>) -> (bool, bool) {
    let settings = read_settings(app);
    (settings.agents_on(), settings.agents_stored_on())
}

/// Whether background mode is on.
pub(crate) fn is_enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}

/// How many main windows a background close has sent away so far, counted as each close starts. A
/// caller that remembers it can tell the window it knew from the one rebuilt after.
pub(crate) fn windows_sent_away() -> u32 {
    SENT_AWAY.load(Ordering::Acquire)
}

/// Background mode as the agent sees it (`cmdr://state`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BackgroundStatus {
    /// The mode is on and this system can do it.
    pub(crate) enabled: bool,
    pub(crate) window_open: bool,
}

pub(crate) fn status() -> BackgroundStatus {
    BackgroundStatus {
        enabled: is_enabled() && platform::tray_available(),
        window_open: !is_windowless(),
    }
}

/// Whether the menu bar item shows: while the mode is on, and while there's no window, which is
/// how a Cmdr that `cmdr` woke with the mode off gets a way back in and out.
fn shows_item(enabled: bool, windowless: bool) -> bool {
    enabled || windowless
}

/// Whether the menu bar item shows once a close has sent the window away: always. A Cmdr that
/// stays alive with no window (the mode on, or agents stored on with the mode off) must never run
/// invisibly: the item is how the person sees it and quits it.
fn item_after_close(mode_on: bool) -> bool {
    shows_item(mode_on, true)
}

/// Setup's part: read the settings, start with no window when this launch asked for none and
/// may (`launch.rs`), and put the menu bar item up when the mode is on or there's no window.
/// Whether agents can reach this Cmdr (the agent socket starts this launch) comes from the same
/// settings. Runs at the end of `setup`, after the main window's per-window steps and the settings
/// watcher.
///
/// `gated_quit` is what every Quit here runs. It comes in first, before anything can offer one.
pub(crate) fn init(app: &AppHandle<Wry>, gated_quit: GatedQuit<Wry>) {
    app.manage(QuitRoad(gated_quit));
    let settings = read_settings(app);
    ENABLED.store(settings.enabled, Ordering::Release);
    AGENTS.store(settings.agents_stored_on(), Ordering::Release);
    CLOSE_SHEET_SHOWN.store(settings.close_sheet_shown, Ordering::Release);
    let ask = launch::this_launch();
    if launch::starts_windowless(ask, settings.enabled, settings.agents_on(), platform::tray_available) {
        log::info!(target: LOG_TARGET, "this launch asked for no window ({ask:?}); Cmdr starts in the background");
        // Out of the Dock now, before the destroy comes back, so no tile shows up in between.
        platform::leave_dock(app);
        go_windowless(app);
    } else if ask != launch::LaunchAsk::default() {
        log::info!(target: LOG_TARGET, "this launch asked for no window ({ask:?}), but nothing could use Cmdr without one, or nothing would show it's running; opening it");
    }
    tray::follow(app, shows_item(settings.enabled, is_windowless()));
}

/// `settings.json` holds a new value for one of the two settings (`settings::store_watch`).
/// Turning the mode off takes the menu bar item down and the login item with it: a Cmdr that
/// started at login with no window and then quit on its first close would be a broken promise.
pub(crate) fn follow_settings(app: &AppHandle<Wry>) {
    let settings = read_settings(app);
    let was_enabled = ENABLED.swap(settings.enabled, Ordering::AcqRel);
    AGENTS.store(settings.agents_stored_on(), Ordering::Release);
    CLOSE_SHEET_SHOWN.store(settings.close_sheet_shown, Ordering::Release);
    if was_enabled == settings.enabled {
        return;
    }
    log::info!(target: LOG_TARGET, "background mode {}", if settings.enabled { "on" } else { "off" });
    tray::follow(app, shows_item(settings.enabled, is_windowless()));
    if !settings.enabled
        && let Err(e) = login_item::set_enabled(false)
    {
        log::warn!(target: LOG_TARGET, "couldn't take Cmdr out of the login items: {e}");
    }
}

/// The main window's `CloseRequested`. Returns `true` when background mode took the close (the
/// caller then prevents it, and the quit gate never sees it); `false` leaves it to the gate.
///
/// The first close asks the frontend to explain what's happening (a one-time sheet); every
/// later close sends the window away at once.
pub(crate) fn on_main_close_requested(app: &AppHandle<Wry>) -> bool {
    if !closes_to_background(is_enabled(), AGENTS.load(Ordering::Acquire), platform::tray_available) {
        return false;
    }
    // A quit is being asked about in this window: it stays, and shows the question again.
    if crate::quit::gate().ask_again() {
        return true;
    }
    if CLOSE_SHEET_SHOWN.load(Ordering::Acquire) {
        go_windowless(app);
    } else {
        ask_about_first_close(app);
    }
    true
}

/// Puts the first-close sheet up, and closes the window anyway if the frontend doesn't say it
/// did within [`CLOSE_SHEET_ACK_WAIT`].
fn ask_about_first_close(app: &AppHandle<Wry>) {
    if CLOSE_SHEET_ASKING.swap(true, Ordering::AcqRel) {
        return; // Already up: a second click on the close button waits for the answer.
    }
    CLOSE_SHEET_ACKED.store(false, Ordering::Release);
    if let Err(e) = BackgroundCloseAsked.emit_to(app, "main") {
        log::warn!(target: LOG_TARGET, "couldn't ask the main window to explain the close: {e}");
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(CLOSE_SHEET_ACK_WAIT).await;
        if CLOSE_SHEET_ACKED.load(Ordering::Acquire) || !CLOSE_SHEET_ASKING.swap(false, Ordering::AcqRel) {
            return;
        }
        log::warn!(target: LOG_TARGET, "the main window didn't put the first-close sheet up; closing it anyway");
        go_windowless(&app);
    });
}

/// The first-close sheet is up: the ack timer stands down, and later closes won't ask again.
fn close_sheet_shown() {
    CLOSE_SHEET_ACKED.store(true, Ordering::Release);
    CLOSE_SHEET_SHOWN.store(true, Ordering::Release);
}

/// The person answered the first-close sheet.
fn close_sheet_answered(app: &AppHandle<Wry>, quit: bool) {
    CLOSE_SHEET_ASKING.store(false, Ordering::Release);
    if quit {
        // The one way out past the gate, the same function the close button used before.
        quit_through_gate(app);
    } else {
        go_windowless(app);
    }
}

/// Sends the main window away and keeps the process: every child window closes the way it
/// always does, and the main window is destroyed off this call's stack (destroying a window
/// inside its own `CloseRequested` is the reentrancy `child_window_lifecycle` avoids).
///
/// ❗ Not while a quit is being asked about: the question would go with the window, and its countdown
/// would stop the work unseen.
fn go_windowless(app: &AppHandle<Wry>) {
    if crate::quit::gate().ask_again() {
        return;
    }
    set_windowless(true);
    SENT_AWAY.fetch_add(1, Ordering::AcqRel);
    for label in app.webview_windows().into_keys() {
        if crate::child_window_lifecycle::is_child_window(&label) {
            crate::child_window_lifecycle::close(app, &label);
        }
    }
    let main_thread_app = app.clone();
    let dispatched = app.run_on_main_thread(move || {
        // Before the destroy, so there's never a moment with a running Cmdr and nothing to show for it.
        tray::follow(&main_thread_app, item_after_close(is_enabled()));
        if let Some(window) = main_thread_app.get_webview_window("main")
            && let Err(e) = window.destroy()
        {
            log::warn!(target: LOG_TARGET, "couldn't destroy the main window: {e}");
        }
    });
    if let Err(e) = dispatched {
        log::warn!(target: LOG_TARGET, "couldn't reach the main thread to destroy the main window: {e}");
    }
}

/// The main window's `Destroyed`, when a background close sent it away. Returns `false` for any
/// other destroy (a quit), which the caller handles as it always has.
///
/// What a reload of the frontend would clear goes here too, because nothing will ever close it
/// now: its dialogs, its archive-password prompt, its open questions, and every pane listing
/// (each with an FSEvents watcher that would keep re-reading a folder nobody shows, and a
/// rebuilt window opens fresh ones). Searches and "Tell me about this" cards lived in the
/// window, so their work stops too.
///
/// `forget_window` is the caller's part of that, for the modules above this one: the open
/// questions, the reveals, and the searches. ❗ It runs here, on this thread, between the prompts
/// and the cards: the order is fixed (`../app_lifecycle_test.rs`).
pub(crate) fn on_main_destroyed<R: Runtime>(app: &AppHandle<R>, forget_window: impl FnOnce(&AppHandle<R>)) -> bool {
    if !is_windowless() {
        return false;
    }
    let ended = crate::listing_host::listings().end_all();
    if let Some(dialogs) = app.try_state::<cmdr_ui_state::SoftDialogTracker>() {
        #[cfg(test)]
        crate::test_support::note_effect("dialogs forgotten");
        dialogs.forget_frontend();
    }
    if let Some(store) = app.try_state::<cmdr_ui_state::ArchivePasswordPromptStore>() {
        #[cfg(test)]
        crate::test_support::note_effect("password prompt cleared");
        store.clear();
    }
    forget_window(app);
    crate::about::cancel_all();
    crate::main_window_visibility::set_visible(false);
    platform::leave_dock(app);
    log::info!(target: LOG_TARGET, "the main window is gone and Cmdr keeps running ({ended} pane listing(s) ended)");
    tray::refresh(app);
    true
}

/// Whether to refuse an `ExitRequested`: the one with no exit code is the last window going
/// away, which in background mode leaves the process running. Every other exit (the menu
/// bar item's Quit, an `AppHandle::exit`) carries a code and goes to the gate as always.
pub(crate) fn keeps_process(code: Option<i32>) -> bool {
    code.is_none() && is_windowless()
}

/// A run event only some OS sends (`platform/`), for `app_lifecycle::on_run_event`'s fallthrough.
pub(crate) fn on_run_event(app: &AppHandle<Wry>, event: &tauri::RunEvent) {
    platform::on_run_event(app, event);
}

/// What a click with no ready window asks the window to do once it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WhenReady {
    /// Only bring the window forward.
    Show,
    /// Run a registry command in the main window, down the Dock's road (a click with Cmdr in
    /// the background).
    Command(&'static str),
    /// Quit through the gate, now that a window can show its question.
    Quit,
}

/// Runs `action` in the main window, opening (or rebuilding) it first. A rebuilt window can't
/// hear anything until its frontend is up, so the action parks until `background_main_ready`. A quit
/// waits for [`WINDOW_TO_ASK_IN`] at most, or a window that can't come up would swallow every quit.
pub(crate) fn when_frontend_ready(app: &AppHandle<Wry>, action: WhenReady) {
    let ready = !is_windowless() && app.get_webview_window("main").is_some();
    if !ready && action == WhenReady::Quit {
        // Before the window, so one that can't be built leaves the quit waiting for its time.
        park(action);
        ask_without_a_window_if_need_be(app.clone());
    }
    if let Err(e) = open_main_window(app) {
        log::warn!(target: LOG_TARGET, "couldn't open the main window: {e}");
        return;
    }
    if ready {
        run(app, action);
    } else if let WhenReady::Command(_) = action {
        park(action);
    }
}

/// Keeps `action` for the window that's coming. One quit is enough, however often it's asked.
fn park(action: WhenReady) {
    let mut pending = PENDING.lock_ignore_poison();
    if action != WhenReady::Quit || !pending.contains(&action) {
        pending.push(action);
    }
}

/// Takes the quit that waits for a window, if one still does.
fn take_parked_quit() -> bool {
    let mut pending = PENDING.lock_ignore_poison();
    let before = pending.len();
    pending.retain(|action| *action != WhenReady::Quit);
    pending.len() < before
}

/// Has the gate ask about a quit that still waits once [`WINDOW_TO_ASK_IN`] is over. Its countdown then
/// ends the wait (and a logout's), and a window that comes up later shows what's left of it. On a
/// thread of its own, like the gate's: a stuck runtime must not hold a quit.
fn ask_without_a_window_if_need_be(app: AppHandle<Wry>) {
    let spawned = std::thread::Builder::new()
        .name("cmdr-quit-window-wait".to_string())
        .spawn(move || {
            std::thread::sleep(WINDOW_TO_ASK_IN);
            if take_parked_quit() {
                log::warn!(target: LOG_TARGET, "no window came up to ask about the quit in; asking without one");
                quit_through_gate(&app);
            }
        });
    if let Err(e) = spawned {
        log::warn!(target: LOG_TARGET, "couldn't wait for the window to ask in: {e}");
    }
}

/// The rebuilt main window's frontend is up and listening: tools may act again, and what was
/// asked meanwhile runs.
fn main_ready(app: &AppHandle<Wry>) {
    if !take_windowless() {
        return;
    }
    log::info!(target: LOG_TARGET, "the main window is back");
    // A Cmdr `cmdr` woke with the mode off drops its item once the window is back: from here on
    // it's an ordinary Cmdr, and closing the window quits.
    tray::follow(app, shows_item(is_enabled(), false));
    // Asked while this window was still on its way: it shows the question now, with the time left.
    let _pending_quit = crate::quit::gate().ask_again();
    let pending = std::mem::take(&mut *PENDING.lock_ignore_poison());
    for action in pending {
        run(app, action);
    }
    tray::refresh(app);
}

fn run(app: &AppHandle<Wry>, action: WhenReady) {
    match action {
        WhenReady::Show => {}
        WhenReady::Command(command_id) => {
            if let Err(e) = ExecuteCommand::new(command_id, CommandRoad::Dock).emit_to(app, "main") {
                log::warn!(target: LOG_TARGET, "couldn't send `{command_id}` to the main window: {e}");
            }
        }
        WhenReady::Quit => quit_through_gate(app),
    }
}

/// `background-close-asked`: the main window's first close in background mode. The window puts
/// up the one-time sheet and answers through `background_close_sheet_shown` and
/// `background_close_sheet_answered`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type, tauri_specta::Event)]
pub struct BackgroundCloseAsked;

#[cfg(test)]
mod tests;
