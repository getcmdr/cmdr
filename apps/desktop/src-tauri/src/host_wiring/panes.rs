//! What the main window's panes hear from this app's parts that hold no app handle of their own.

use std::collections::BTreeSet;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use tauri::AppHandle;
use tauri_specta::Event as _;

use crate::ignore_poison::IgnorePoison;
use crate::window_events::TagsMayHaveChanged;

/// The window with the panes. Set by [`install`]; nothing in a test binary.
static PANES: OnceLock<Panes> = OnceLock::new();

struct Panes {
    app: AppHandle,
    retagged: RetaggedRows,
}

/// Connects the panes. Once, in `setup()`, with the drives.
pub(super) fn install(app: &AppHandle) {
    let _ = PANES.set(Panes {
        app: app.clone(),
        retagged: RetaggedRows::default(),
    });
}

/// The app whose main window holds the panes, `None` with no window to tell.
pub(super) fn window() -> Option<&'static AppHandle> {
    PANES.get().map(|panes| &panes.app)
}

/// Whether there's a window whose panes a watch could refresh.
pub(super) fn can_refresh() -> bool {
    window().is_some()
}

/// Tells the panes that the tags of these rows may read differently on disk now
/// (`tags-may-have-changed`), a frame's worth per event: an undo of 10,000 files reports each on
/// its own.
pub(super) fn tags_may_have_changed(paths: Vec<String>) {
    let Some(panes) = PANES.get() else {
        return;
    };
    if panes.retagged.add(paths) {
        tauri::async_runtime::spawn(async {
            tokio::time::sleep(RetaggedRows::WINDOW).await;
            let paths = panes.retagged.take();
            if let Err(e) = (TagsMayHaveChanged { paths }).emit_to(&panes.app, "main") {
                log::warn!(target: "tags", "couldn't tell the main window which rows were retagged: {e}");
            }
        });
    }
}

/// The retagged rows no event has carried yet, each path once.
// DEFAULT-OK: nothing was retagged yet.
#[derive(Default)]
struct RetaggedRows {
    open: Mutex<BTreeSet<String>>,
}

impl RetaggedRows {
    /// How long a row waits for company: one display frame at 60 Hz.
    const WINDOW: Duration = Duration::from_millis(16);

    /// Adds `paths`, and answers whether they opened a batch, whose [`Self::take`] the caller
    /// then schedules.
    #[must_use = "an opened batch is the caller's to send"]
    fn add(&self, paths: Vec<String>) -> bool {
        let mut open = self.open.lock_ignore_poison();
        let opens = open.is_empty() && !paths.is_empty();
        open.extend(paths);
        opens
    }

    /// The batch, to send now. Empty afterwards, so the next row opens another.
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.open.lock_ignore_poison())
            .into_iter()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_string()).collect()
    }

    #[test]
    fn a_burst_of_retagged_rows_goes_out_as_one_event_naming_each_once() {
        let rows = RetaggedRows::default();

        assert!(rows.add(paths(&["/a"])), "the first row schedules the event");
        assert!(!rows.add(paths(&["/b", "/a"])), "the rest join it");
        assert_eq!(rows.take(), paths(&["/a", "/b"]));

        assert!(rows.add(paths(&["/a"])), "a row after the event opens the next");
    }

    #[test]
    fn no_rows_schedule_no_event() {
        assert!(!RetaggedRows::default().add(Vec::new()));
    }
}
