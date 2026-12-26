//! Position+size memory for child windows.
//!
//! `crate::window_state` persists the main window. Child windows split two ways:
//!
//! - **Settings, Debug, Shortcuts, Queue: in-session only.** They're modal-feeling and should
//!   reappear centered on the main window each launch, not in a stale spot from days ago. Within a
//!   session, reopening one lands back where the user last had it. Their pages report rects via
//!   `trackOwnRect` → `set_child_window_rect`.
//! - **File viewers: across launches** (#1604). Every `viewer-*` window shares ONE slot,
//!   [`VIEWER_KEY`], so the last viewer moved or resized wins and the next one opens at that
//!   frame. The backend records it from the window's own `Moved`/`Resized` events
//!   ([`record_viewer_frame`]), so the viewer webview (the highest-risk one) needs no geometry
//!   permissions and no write path. The slot is written, debounced, to [`VIEWER_STATE_FILE_NAME`].
//!
//! All rects are logical pixels, which is what the frontend's `WebviewWindow` options take.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tauri::{AppHandle, Manager, Runtime, Window};
use tokio::sync::Notify;

use crate::ignore_poison::IgnorePoison;

/// The one slot all viewer windows share. The frontend reads it with
/// `get_child_window_rect("viewer")` when it opens a viewer.
pub const VIEWER_KEY: &str = "viewer";

/// On-disk home of the viewer slot, in the data dir. Logical pixels, unlike `.window-state.json`.
const VIEWER_STATE_FILE_NAME: &str = "viewer-window-state.json";

/// Coalesces a drag into one write, matching `window_state`'s debounce.
const WRITE_DEBOUNCE: Duration = Duration::from_millis(750);

const LOG_TARGET: &str = "child_window_state";

/// Logical-pixel rectangle. `f64` mirrors what Tauri's `LogicalPosition` /
/// `LogicalSize` use on the wire.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize, specta::Type)]
pub struct ChildWindowRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl ChildWindowRect {
    /// A rect a window could actually have: finite, with a real size. Guards the file load
    /// against a hand-edited or torn value that would open a viewer off in nowhere.
    fn is_plausible(&self) -> bool {
        [self.x, self.y, self.width, self.height].iter().all(|v| v.is_finite()) && self.width > 0.0 && self.height > 0.0
    }
}

/// Whether `label` names a file viewer window (`viewer-<timestamp>`, see `open-viewer.ts`).
pub fn is_viewer_label(label: &str) -> bool {
    label.starts_with("viewer-")
}

/// Mutex-guarded map keyed by window label (or [`VIEWER_KEY`]), plus the viewer slot's disk
/// backing.
///
/// Invariant: the lock covers plain map access only, never a window call (same rule and reason
/// as `crate::window_state::WindowStateStore`).
#[derive(Default)]
pub struct ChildWindowRectStore {
    rects: Mutex<HashMap<String, ChildWindowRect>>,
    /// Set only when the store has a disk file; poked when the viewer slot changes.
    flush_requested: Option<Arc<Notify>>,
    path: Option<PathBuf>,
}

impl ChildWindowRectStore {
    /// An in-memory store with no disk backing (no data dir, and tests).
    pub fn new() -> Self {
        Self::default()
    }

    /// Loads the viewer slot from `path` and remembers the path for later writes. A missing or
    /// unreadable file starts empty: losing it costs one viewer opening at the default size.
    fn load(path: PathBuf) -> Self {
        let mut rects = HashMap::new();
        if let Some(rect) = read_viewer_rect(&path) {
            rects.insert(VIEWER_KEY.to_string(), rect);
        }
        Self {
            rects: Mutex::new(rects),
            flush_requested: Some(Arc::new(Notify::new())),
            path: Some(path),
        }
    }

    pub fn get(&self, label: &str) -> Option<ChildWindowRect> {
        self.rects.lock_ignore_poison().get(label).copied()
    }

    pub fn set(&self, label: String, rect: ChildWindowRect) {
        let persisted = label == VIEWER_KEY;
        self.rects.lock_ignore_poison().insert(label, rect);
        if persisted && let Some(notify) = &self.flush_requested {
            notify.notify_one();
        }
    }

    /// Writes the viewer slot to disk, atomically. Never touches a window, so any thread may call
    /// it. A no-op without a path or before any viewer frame was recorded.
    pub fn write_to_disk(&self) {
        let (Some(path), Some(rect)) = (&self.path, self.get(VIEWER_KEY)) else {
            return;
        };
        let json = match serde_json::to_string_pretty(&HashMap::from([(VIEWER_KEY, rect)])) {
            Ok(json) => json,
            Err(e) => {
                log::warn!(target: LOG_TARGET, "Couldn't serialize the viewer frame: {e}");
                return;
            }
        };
        let tmp = path.with_extension("json.tmp");
        if let Err(e) = cmdr_fs::durable::durable_write_json(path, &tmp, &json) {
            log::warn!(target: LOG_TARGET, "Couldn't write {VIEWER_STATE_FILE_NAME}: {e}");
        }
    }
}

fn read_viewer_rect(path: &Path) -> Option<ChildWindowRect> {
    // Absent on first launch, which is not worth logging.
    let contents = std::fs::read_to_string(path).ok()?;
    match serde_json::from_str::<HashMap<String, ChildWindowRect>>(&contents) {
        Ok(map) => map.get(VIEWER_KEY).copied().filter(ChildWindowRect::is_plausible),
        Err(e) => {
            log::warn!(target: LOG_TARGET, "Ignoring unreadable {VIEWER_STATE_FILE_NAME}: {e}");
            None
        }
    }
}

/// Registers the store (with the viewer slot loaded from the data dir) and starts its debounced
/// writer. Without a data dir the store still works, in memory only.
pub fn init<R: Runtime>(app: &AppHandle<R>) {
    let store = match crate::config::resolved_app_data_dir(app) {
        Ok(dir) => ChildWindowRectStore::load(dir.join(VIEWER_STATE_FILE_NAME)),
        Err(e) => {
            log::warn!(target: LOG_TARGET, "No data dir, the viewer frame won't persist: {e}");
            ChildWindowRectStore::new()
        }
    };
    if let Some(notify) = store.flush_requested.clone() {
        let app = app.clone();
        // Subscribes rather than polls: an idle app does no work.
        tauri::async_runtime::spawn(async move {
            loop {
                notify.notified().await;
                tokio::time::sleep(WRITE_DEBOUNCE).await;
                if let Some(store) = app.try_state::<ChildWindowRectStore>() {
                    store.write_to_disk();
                }
            }
        });
    }
    app.manage(store);
}

/// Final synchronous write on app exit, so a resize inside the debounce isn't lost.
pub fn save_on_exit<R: Runtime>(app: &AppHandle<R>) {
    if let Some(store) = app.try_state::<ChildWindowRectStore>() {
        store.write_to_disk();
    }
}

/// Records a viewer window's frame into the shared viewer slot. Call on its `Moved` and
/// `Resized` events.
///
/// Records the whole frame on either event (a move alone would pair one viewer's position with
/// another's size). Skips the frames that aren't the user's choice: mid-slide
/// (`child_window_lifecycle::accepts_rect_write`), hidden (placement before the page shows it),
/// minimized, maximized, and fullscreen. Un-maximizing comes back as a `Resized` to the user's own
/// size, which then records.
///
/// Every window query runs before the store's lock is taken (see the store's invariant). This
/// runs on the main thread, where the getters answer inline.
pub fn record_viewer_frame<R: Runtime>(window: &Window<R>) {
    if !is_viewer_label(window.label()) || !crate::child_window_lifecycle::accepts_rect_write(window.label()) {
        return;
    }
    let is = |flag: tauri::Result<bool>| flag.unwrap_or(false);
    if !is(window.is_visible()) || is(window.is_minimized()) || is(window.is_maximized()) || is(window.is_fullscreen())
    {
        return;
    }
    let (Ok(position), Ok(size), Ok(scale)) = (window.outer_position(), window.inner_size(), window.scale_factor())
    else {
        return;
    };
    let rect = ChildWindowRect {
        x: f64::from(position.x) / scale,
        y: f64::from(position.y) / scale,
        width: f64::from(size.width) / scale,
        height: f64::from(size.height) / scale,
    };
    if !rect.is_plausible() {
        return;
    }
    if let Some(store) = window.app_handle().try_state::<ChildWindowRectStore>() {
        store.set(VIEWER_KEY.to_string(), rect);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, width: f64, height: f64) -> ChildWindowRect {
        ChildWindowRect { x, y, width, height }
    }

    fn file_in(dir: &Path) -> PathBuf {
        dir.join(VIEWER_STATE_FILE_NAME)
    }

    #[test]
    fn the_viewer_frame_survives_a_restart() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = ChildWindowRectStore::load(file_in(dir.path()));
        store.set(VIEWER_KEY.to_string(), rect(120.0, 80.0, 1400.0, 900.0));
        store.write_to_disk();

        let reloaded = ChildWindowRectStore::load(file_in(dir.path()));
        assert_eq!(reloaded.get(VIEWER_KEY), Some(rect(120.0, 80.0, 1400.0, 900.0)));
    }

    #[test]
    fn settings_and_other_child_windows_stay_in_session_only() {
        // They deliberately reopen centered on main each launch.
        let dir = tempfile::tempdir().expect("tempdir");
        let store = ChildWindowRectStore::load(file_in(dir.path()));
        store.set("settings".to_string(), rect(1.0, 2.0, 3.0, 4.0));
        store.set(VIEWER_KEY.to_string(), rect(5.0, 6.0, 7.0, 8.0));
        store.write_to_disk();

        let reloaded = ChildWindowRectStore::load(file_in(dir.path()));
        assert_eq!(reloaded.get("settings"), None);
        assert_eq!(reloaded.get(VIEWER_KEY), Some(rect(5.0, 6.0, 7.0, 8.0)));
    }

    #[test]
    fn nothing_is_written_before_a_viewer_frame_exists() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = ChildWindowRectStore::load(file_in(dir.path()));
        store.set("debug".to_string(), rect(1.0, 2.0, 3.0, 4.0));
        store.write_to_disk();
        assert!(!file_in(dir.path()).exists());
    }

    #[test]
    fn a_corrupt_file_loads_as_empty() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(file_in(dir.path()), "{not json").expect("write garbage");
        assert_eq!(ChildWindowRectStore::load(file_in(dir.path())).get(VIEWER_KEY), None);
    }

    #[test]
    fn an_implausible_saved_frame_is_dropped() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            file_in(dir.path()),
            r#"{"viewer":{"x":10.0,"y":10.0,"width":0.0,"height":600.0}}"#,
        )
        .expect("write file");
        assert_eq!(ChildWindowRectStore::load(file_in(dir.path())).get(VIEWER_KEY), None);
    }

    #[test]
    fn writing_leaves_no_temp_file_behind() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = ChildWindowRectStore::load(file_in(dir.path()));
        store.set(VIEWER_KEY.to_string(), rect(1.0, 2.0, 300.0, 400.0));
        store.write_to_disk();
        assert!(!dir.path().join("viewer-window-state.json.tmp").exists());
    }

    #[test]
    fn viewer_labels_are_recognized() {
        assert!(is_viewer_label("viewer-1733212345678"));
        assert!(!is_viewer_label("viewer"));
        assert!(!is_viewer_label("settings"));
        assert!(!is_viewer_label("main"));
    }
}
