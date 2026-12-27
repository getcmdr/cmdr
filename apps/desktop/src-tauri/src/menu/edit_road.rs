//! Where an Edit row's pick goes: the main window's command, the queue's rows, or the focused
//! window's text field. One decision for both bars and every window.

use tauri::{AppHandle, Manager};

use super::native_edit::{NativeEditSelector, native_edit_selector_for};
use super::{
    EDIT_COPY_ID, EDIT_CUT_ID, EDIT_PASTE_ID, EDIT_UNDO_ID, SELECT_ALL_ID, VIEWER_EDIT_CUT_ID, VIEWER_EDIT_PASTE_ID,
};

/// Which windows hold focus, as far as the Edit rows care.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct FocusedWindows {
    pub main: bool,
    pub queue: bool,
}

pub(crate) fn focused_windows(app: &AppHandle<tauri::Wry>) -> FocusedWindows {
    let focused = |label: &str| {
        app.get_webview_window(label)
            .is_some_and(|w| w.is_focused().unwrap_or(false))
    };
    FocusedWindows {
        main: focused("main"),
        queue: focused("queue"),
    }
}

/// Where an Edit row's pick goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EditRoad {
    /// The main window decides between file and text semantics (`execute-command`).
    MainCommand(&'static str),
    /// The queue selects its rows, never its text.
    QueueSelectAll,
    /// The focused window's focused text field does the edit: on macOS the responder chain
    /// (`super::focused_field_edit`), elsewhere the page itself (`page_bar::pick` hands it back).
    FieldEdit(NativeEditSelector),
}

/// Where Edit row `menu_id`'s pick goes with `focus`, or `None` for a row that isn't one.
///
/// - The viewer bar's Cut and Paste always edit its search box, the only editable thing in that
///   window (and why they're greyed while it lacks focus). ❗ Never the main bar's rule: that one
///   asks whether the MAIN window is focused, and a viewer pick would answer no and land in the same
///   place by accident rather than by rule.
/// - The main bar's five go through `execute-command` in the main window, so the frontend decides
///   between file and text semantics (Undo: the focused field's text, else the operation log). Select all in the queue checks its rows. Anywhere else the
///   focused field does the text edit: without it, ⌘A would be dead in a Settings field on macOS
///   (the accelerator fires before the webview sees the key, and the file-scoped guard drops it).
pub(crate) fn edit_road(menu_id: &str, focus: FocusedWindows) -> Option<EditRoad> {
    if menu_id == VIEWER_EDIT_CUT_ID || menu_id == VIEWER_EDIT_PASTE_ID {
        return native_edit_selector_for(menu_id).map(EditRoad::FieldEdit);
    }
    let command_id = match menu_id {
        EDIT_UNDO_ID => "edit.undo",
        EDIT_CUT_ID => "edit.cut",
        EDIT_COPY_ID => "edit.copy",
        EDIT_PASTE_ID => "edit.paste",
        SELECT_ALL_ID => "selection.selectAll",
        _ => return None,
    };
    if focus.main {
        return Some(EditRoad::MainCommand(command_id));
    }
    if menu_id == SELECT_ALL_ID && focus.queue {
        return Some(EditRoad::QueueSelectAll);
    }
    native_edit_selector_for(menu_id).map(EditRoad::FieldEdit)
}

/// Runs an Edit row's `road`.
pub(super) fn run_edit_road(app: &AppHandle<tauri::Wry>, road: EditRoad) {
    use tauri_specta::Event as _;
    match road {
        EditRoad::MainCommand(command_id) => {
            // A page bar's click on an Edit row says `MenuBar` too, ❌ not its own `BarClick`: an open
            // dialog's menu claim on Select all (`SyncDialog`, the operation log) hears only that road.
            let _ = crate::window_events::ExecuteCommand::new(command_id, crate::window_events::CommandRoad::MenuBar)
                .emit_to(app, "main");
        }
        // On macOS the queue's own keydown never sees ⌘A (the native accelerator fires first), so
        // this event is the key's only road there. Off macOS no bar wears the key, and the queue's
        // keydown runs it (`routes/queue/+page.svelte`); a page bar's pick still lands here.
        EditRoad::QueueSelectAll => {
            if let Err(e) = crate::window_events::QueueSelectAll.emit_to(app, "queue") {
                log::warn!(target: "menu", "failed to emit queue-select-all: {e}");
            }
        }
        // macOS sends the selector down the responder chain, as a Predefined item would. Elsewhere
        // only a page's pick reaches an Edit row, and `page_bar::pick` hands the edit back to the page
        // before it gets here; the seam's Windows and Linux arms run nothing.
        EditRoad::FieldEdit(selector) => super::focused_field_edit::run_in_focused_window(app, selector),
    }
}

/// What `edit_road` hears for a pick from the page in window `label`.
pub(crate) fn windows_of_page(label: &str) -> FocusedWindows {
    FocusedWindows {
        main: label == "main",
        queue: label == "queue",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ⌘Z (Edit > Undo, Custom on macOS) asks the main window, whose frontend undoes a focused
    /// field's text or else opens the operation log: ❌ never AppKit's `undo:` there, which reaches
    /// WebKit's document-wide undo stack and could revert a field that has lost focus. Every other
    /// window (Settings, the queue) has only text to undo, so the responder chain takes it.
    #[test]
    fn undo_asks_the_main_window_and_sends_undo_to_a_field_anywhere_else() {
        let main = FocusedWindows {
            main: true,
            queue: false,
        };
        assert_eq!(edit_road(EDIT_UNDO_ID, main), Some(EditRoad::MainCommand("edit.undo")));
        for elsewhere in [
            FocusedWindows::default(),
            FocusedWindows {
                main: false,
                queue: true,
            },
        ] {
            assert_eq!(
                edit_road(EDIT_UNDO_ID, elsewhere),
                Some(EditRoad::FieldEdit(NativeEditSelector::Undo))
            );
        }
    }
}
