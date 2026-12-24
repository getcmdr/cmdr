//! Custom themes, the app side: the themes folder, safe reads, the last good theme, the commands,
//! the `cmdr-theme-changed` event, and the native window fills. Everything about a theme that
//! isn't I/O (the key table, parsing, the merge, completion) is `cmdr-theme`'s. Rust is the one
//! source of the applied theme: every window, restricted ones included, reads it over IPC.
//!
//! Threading: the host's state sits behind one mutex, taken only off the main thread. A Tauri
//! getter that waits on the main thread (`Window::theme`) runs BEFORE the lock, and the fills are
//! painted AFTER it, so a main-thread handler that needs the host spawns rather than locks.
//! The watcher's slot (`WATCH`) is taken under the host's lock (lock order: host, then watch),
//! and on its own by the focus re-stat and quit; its worker re-reads through `read` holding
//! neither.

mod fill;
mod folder;
mod host;
mod last_good;
mod listing;
mod read;
mod selection;
mod starter_file;
mod watch;

use std::collections::BTreeSet;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, Runtime};
use tauri_specta::Event;

use crate::ignore_poison::IgnorePoison;

pub use fill::ThemeSupport;
pub use host::ActiveTheme;
use host::ThemeHost;
pub use listing::ThemeList;
use selection::PolicyPins;
use watch::{Change, Watch, Watching};

const LOG_TARGET: &str = "themes";

/// How long a command waits on theme file work before answering with what it has. The data dir
/// is local, so this only guards against a wedged disk.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);

/// The active theme changed (a new selection, a save, a policy change). Same payload as
/// `get_active_theme`.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct CmdrThemeChanged {
    pub theme: ActiveTheme,
}

/// A new starter theme file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StarterTheme {
    /// Its path, to open in the text editor.
    pub path: String,
    /// The `theme.active` value that selects it.
    pub selection: String,
}

/// Why the themes folder couldn't be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ThemeFolderError {
    /// The folder or a file in it couldn't be created or written.
    Unwritable,
    /// The disk didn't answer in time.
    TimedOut,
}

static HOST: OnceLock<Mutex<ThemeHost>> = OnceLock::new();
/// The last theme the host published, readable without waiting on a read in progress.
static PUBLISHED: Mutex<Option<ActiveTheme>> = Mutex::new(None);
/// The theme file watch, running while a supported file theme is selected.
static WATCH: Mutex<Watching> = Mutex::new(Watching::new());

fn host<R: Runtime>(app: &AppHandle<R>) -> Option<&'static Mutex<ThemeHost>> {
    if let Some(host) = HOST.get() {
        return Some(host);
    }
    let data_dir = match crate::config::resolved_app_data_dir(app) {
        Ok(dir) => dir,
        Err(e) => {
            log::warn!(target: LOG_TARGET, "Themes are off: no app data dir ({e})");
            return None;
        }
    };
    let pins = PolicyPins::of(&crate::managed_policy::current());
    Some(HOST.get_or_init(|| Mutex::new(ThemeHost::new(data_dir, pins))))
}

/// Reads the selected theme once at launch, off the main thread. Fills wait for the main
/// window's `set_theme_support`.
pub fn init<R: Runtime>(app: &AppHandle<R>) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        // allowed-discarded-outcome: the read publishes the theme to every window itself
        ensure_started(&app);
    });
}

/// `theme.active` moved and `settings.json` holds it (`settings::store_watch`). The read runs off
/// the settings watcher's thread, so a slow theme read never holds up the next settings change.
pub fn follow_selection<R: Runtime>(app: &AppHandle<R>) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        // allowed-discarded-outcome: the read publishes the theme to every window itself
        read_selection(&app);
    });
}

/// The organization's policy changed: its pins (and maybe `theme.active` itself) moved. The
/// re-read takes both from the policy as it is now.
pub fn on_policy_applied<R: Runtime>(app: &AppHandle<R>) {
    // The hand-off itself, for the order test: what it starts runs on another thread.
    #[cfg(test)]
    log::info!(target: crate::managed_policy::testing::HANDED_OFF, "themes");
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        // allowed-discarded-outcome: the read publishes the theme to every window itself
        read_selection(&app);
    });
}

/// The main window's light or dark changed: repaint the fills in the new mode.
pub fn on_scheme_changed<R: Runtime>(app: &AppHandle<R>) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || refill(&app));
}

/// The app came back to the front: events can be lost across sleep, so the watched file gets one
/// more look. A stat, off the main thread.
pub fn on_app_focused() {
    tauri::async_runtime::spawn_blocking(|| WATCH.lock_ignore_poison().restat());
}

/// The app is quitting: stop the watch.
pub fn stop_watching() {
    WATCH.lock_ignore_poison().stop();
}

/// The active theme, read now if the launch read hasn't happened yet.
fn ensure_started<R: Runtime>(app: &AppHandle<R>) -> ActiveTheme {
    read(app, Read::IfNotStarted)
}

/// Reads `theme.active` (through the policy) and the theme it names, then publishes it to every
/// window and repaints the fills. Blocking.
fn read_selection<R: Runtime>(app: &AppHandle<R>) -> ActiveTheme {
    read(app, Read::Always)
}

#[derive(Clone, PartialEq, Eq)]
enum Read {
    Always,
    /// The watcher saw the file `selection` names move to `new_name`: read, and if that's still
    /// the selection, say renamed rather than gone.
    Renamed {
        selection: String,
        new_name: String,
    },
    /// Only the launch read: a caller racing it gets its result. Decided under the host's lock, so
    /// two racing callers can't both read (the second would call a file missing at launch
    /// `FileMissing`, as if it went away mid-session).
    IfNotStarted,
}

fn read<R: Runtime>(app: &AppHandle<R>, when: Read) -> ActiveTheme {
    let Some(host) = host(app) else {
        return house_theme();
    };
    let system_dark = system_dark(app);
    let labels = open_labels(app);
    let policy = crate::managed_policy::current();
    let (theme, plan) = {
        let mut host = host.lock_ignore_poison();
        if when == Read::IfNotStarted && host.started() {
            return host.active().clone();
        }
        let settings = std::fs::read_to_string(host.data_dir().join("settings.json")).ok();
        let value = selection::stored_value(settings.as_deref(), &policy);
        host.set_pins(PolicyPins::of(&policy));
        host.select(&value);
        if let Read::Renamed { selection, new_name } = &when
            && host.active().selection == *selection
        {
            host.mark_renamed(new_name);
        }
        let theme = host.active().clone();
        rewatch(app, &host);
        let mode = host.mode(system_dark);
        let plan = host.plan_fills(&labels, mode);
        (theme, plan)
    };
    publish(app, &theme);
    paint(app, plan);
    theme
}

/// Starts, keeps, or stops the watch to match what `host` selects now. Called under the host's
/// lock, so two reads can't arm out of order.
fn rewatch<R: Runtime>(app: &AppHandle<R>, host: &ThemeHost) {
    WATCH.lock_ignore_poison().follow(host.watch_spec(), |spec| {
        let app = app.clone();
        let selection = spec.selection.clone();
        Watch::start(spec, watch::GRACE, move |change| {
            on_file_change(&app, &selection, change);
        })
    });
}

/// The watcher's report, on its worker thread: re-read the selection, which publishes. A file
/// that's gone keeps its last good theme with `FileMissing` (the read finds it missing).
fn on_file_change<R: Runtime>(app: &AppHandle<R>, selection: &str, change: Change) {
    log::debug!(target: LOG_TARGET, "The theme file changed: {change:?}");
    let when = match change {
        Change::Changed | Change::Gone => Read::Always,
        Change::Renamed(new_name) => Read::Renamed {
            selection: selection.to_owned(),
            new_name,
        },
    };
    read(app, when);
}

/// Repaints the fills for the current theme and mode. Blocking.
fn refill<R: Runtime>(app: &AppHandle<R>) {
    let Some(host) = host(app) else {
        return;
    };
    let system_dark = system_dark(app);
    let labels = open_labels(app);
    let plan = {
        let mut host = host.lock_ignore_poison();
        let mode = host.mode(system_dark);
        host.plan_fills(&labels, mode)
    };
    paint(app, plan);
}

fn publish<R: Runtime>(app: &AppHandle<R>, theme: &ActiveTheme) {
    *PUBLISHED.lock_ignore_poison() = Some(theme.clone());
    let event = CmdrThemeChanged { theme: theme.clone() };
    if let Err(e) = event.emit(app) {
        log::warn!(target: LOG_TARGET, "Couldn't emit cmdr-theme-changed: {e}");
    }
}

fn published() -> ActiveTheme {
    PUBLISHED.lock_ignore_poison().clone().unwrap_or_else(house_theme)
}

fn house_theme() -> ActiveTheme {
    ActiveTheme::house(selection::HOUSE)
}

/// Whether the app shows dark right now, as the main window reports it. Waits on the main
/// thread: never call it holding the host's lock.
fn system_dark<R: Runtime>(app: &AppHandle<R>) -> bool {
    app.get_webview_window("main")
        .and_then(|window| window.theme().ok())
        .is_some_and(|theme| theme == tauri::Theme::Dark)
}

fn open_labels<R: Runtime>(app: &AppHandle<R>) -> BTreeSet<String> {
    app.webview_windows().into_keys().collect()
}

fn paint<R: Runtime>(app: &AppHandle<R>, plan: Vec<(String, String)>) {
    for (label, hex) in plan {
        let (Some(window), Some((r, g, b, a))) = (app.get_webview_window(&label), fill::channels(&hex)) else {
            continue;
        };
        if let Err(e) = window.set_background_color(Some(tauri::window::Color(r, g, b, a))) {
            // allowed-log-private: a window label (`main`, `viewer-3`), the app's own name for it
            log::warn!(target: LOG_TARGET, "Couldn't set the {label} window's fill: {e}");
        }
    }
}

/// The theme every window applies: the payload, the host's problems, and the policy's marks.
#[tauri::command]
#[specta::specta]
pub async fn get_active_theme(app: AppHandle) -> ActiveTheme {
    cmdr_fs::deadline::blocking_with_timeout(COMMAND_TIMEOUT, published(), move || ensure_started(&app)).await
}

/// Re-reads the selected theme now ("Reload theme") and publishes it.
#[tauri::command]
#[specta::specta]
pub async fn reload_theme(app: AppHandle) -> ActiveTheme {
    cmdr_fs::deadline::blocking_with_timeout(COMMAND_TIMEOUT, published(), move || read_selection(&app)).await
}

/// The themes to pick from: the house look, the built-ins, and the files in the themes folder.
#[tauri::command]
#[specta::specta]
pub async fn list_themes(app: AppHandle) -> ThemeList {
    cmdr_fs::deadline::blocking_with_timeout(COMMAND_TIMEOUT, listing::list_themes(None), move || {
        listing::list_themes(crate::config::resolved_app_data_dir(&app).ok().as_deref())
    })
    .await
}

/// Writes a starter theme at the painting theme's values (the house look's when none) into the
/// themes folder, creating it if needed. Selecting it is the caller's move.
#[tauri::command]
#[specta::specta]
pub async fn create_starter_theme(app: AppHandle) -> Result<StarterTheme, ThemeFolderError> {
    cmdr_fs::deadline::blocking_with_timeout(COMMAND_TIMEOUT, Err(ThemeFolderError::TimedOut), move || {
        let host = host(&app).ok_or(ThemeFolderError::Unwritable)?;
        let (data_dir, painted) = {
            let host = host.lock_ignore_poison();
            (host.data_dir().to_path_buf(), host.painted().cloned())
        };
        let path = starter_file::create_starter(&data_dir, painted.as_ref()).map_err(|e| {
            log::warn!(target: LOG_TARGET, "Couldn't write a starter theme: {e}");
            ThemeFolderError::Unwritable
        })?;
        let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
        Ok(StarterTheme {
            selection: selection::file_value(name),
            path: path.to_string_lossy().into_owned(),
        })
    })
    .await
}

/// Makes sure the themes folder exists and returns its path, for the caller to show (in a pane,
/// like the agent's memory folder). The folder is created here and by the starter theme only.
#[tauri::command]
#[specta::specta]
pub async fn open_themes_folder(app: AppHandle) -> Result<String, ThemeFolderError> {
    cmdr_fs::deadline::blocking_with_timeout(COMMAND_TIMEOUT, Err(ThemeFolderError::TimedOut), move || {
        let data_dir = crate::config::resolved_app_data_dir(&app).map_err(|_| ThemeFolderError::Unwritable)?;
        let folder = folder::themes_folder(&data_dir);
        std::fs::create_dir_all(&folder).map_err(|e| {
            log::warn!(target: LOG_TARGET, "Couldn't create the themes folder: {e}");
            ThemeFolderError::Unwritable
        })?;
        Ok(folder.to_string_lossy().into_owned())
    })
    .await
}

/// The main window's report of what the webview can do: `color-mix()` and forced colors. Sent
/// at launch and again whenever forced colors toggle. Until the first report, Rust paints no
/// fill (and runs no watcher).
#[tauri::command]
#[specta::specta]
pub async fn set_theme_support(app: AppHandle, support: ThemeSupport) {
    // Fire and forget: the repaint waits on the main thread, which the caller needn't.
    tauri::async_runtime::spawn_blocking(move || {
        let Some(host) = host(&app) else {
            return;
        };
        let changed = {
            let mut host = host.lock_ignore_poison();
            let changed = host.set_support(support);
            if changed {
                rewatch(&app, &host);
            }
            changed
        };
        if changed {
            log::debug!(target: LOG_TARGET, "Theme support: {support:?}");
            refill(&app);
        }
    });
}

/// A window opener's report: the window `label` opened `opaque` or as glass, and the theme fill
/// it painted at creation (`#rrggbbaa`, `None` for the house fill). From here on, the window's
/// fill is Rust's, so a creation fill the theme moved past since the opener read it is repainted
/// at once.
#[tauri::command]
#[specta::specta]
pub async fn set_window_material(app: AppHandle, label: String, opaque: bool, fill: Option<String>) {
    // Fire and forget, like the support report: the repaint waits on the main thread.
    tauri::async_runtime::spawn_blocking(move || {
        let Some(host) = host(&app) else {
            return;
        };
        host.lock_ignore_poison().report_window(&label, opaque, fill.as_deref());
        refill(&app);
    });
}
