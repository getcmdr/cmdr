//! Why a native file or app picker answered nothing: the person cancelled it, or macOS
//! refused to make its panel.
//!
//! After an update replaces `Cmdr.app` on disk under the running process, AppKit can return
//! nil for `+[NSOpenPanel openPanel]` / `+[NSSavePanel savePanel]` (CRASH-6AUVK, CRASH-466RV).
//! Both ends read that as a cancel, so nothing crashes, but then the picker silently never
//! appears. Every picker call site asks [`take_reason`] right after an empty answer (the
//! webview through [`take_empty_pick_reason`]) and, on [`EmptyPickReason::PanelRefused`],
//! says a restart fixes it.
//!
//! Two sources feed it: `rfd`'s flag (`vendor/rfd/CMDR-PATCH.md` Change 3), which covers every
//! `tauri-plugin-dialog` picker, and [`note_panel_refused`], which Cmdr's own panel
//! (`file_system/tool_wiring/app_picker`) calls. Each read clears both, so a
//! refusal is told once. A flag, not a typed return, because `rfd`'s answer is an `Option`
//! that `tauri-plugin-dialog` hands the webview as `null`.

use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;

/// Set when Cmdr's own panel came back nil; `rfd` keeps its own flag for its panels.
static OWN_PANEL_REFUSED: AtomicBool = AtomicBool::new(false);

/// Why the last picker answered nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum EmptyPickReason {
    /// The person closed the picker without choosing.
    Cancelled,
    /// macOS returned no panel, so no picker appeared. Seen after a silent update replaced
    /// the app bundle; restarting the app fixes it.
    PanelRefused,
}

/// `native-picker-refused`: a picker the MENU opened ("Open with > Other…") never appeared,
/// because macOS returned no panel. The main window says a restart fixes it. A picker the
/// webview opened asks [`take_empty_pick_reason`] instead and says it in its own window.
#[derive(Debug, Clone, Serialize, serde::Deserialize, specta::Type, tauri_specta::Event)]
pub struct NativePickerRefused;

/// Records that Cmdr's own panel came back nil.
#[allow(
    dead_code,
    reason = "only macOS makes a panel of its own; every other OS's picker goes through rfd's flag"
)]
pub(crate) fn note_panel_refused() {
    OWN_PANEL_REFUSED.store(true, Ordering::Relaxed);
}

/// Why the picker that just answered nothing did so, clearing the record.
pub(crate) fn take_reason() -> EmptyPickReason {
    // Both swaps run, so neither flag outlives this read.
    let own = OWN_PANEL_REFUSED.swap(false, Ordering::Relaxed);
    // Always `false` off macOS, where `rfd` never sees a nil panel.
    let rfd = rfd::take_panel_refused();
    if own || rfd {
        EmptyPickReason::PanelRefused
    } else {
        EmptyPickReason::Cancelled
    }
}

/// Why the picker this window just opened answered nothing. The webview calls it right
/// after a `null` from `@tauri-apps/plugin-dialog`'s `open` / `save`, or from a Cmdr command
/// that shows a picker.
#[tauri::command]
#[specta::specta]
pub fn take_empty_pick_reason() -> EmptyPickReason {
    take_reason()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_own_panel_is_told_once_then_reads_as_a_cancel() {
        let _ = take_reason();
        assert_eq!(take_reason(), EmptyPickReason::Cancelled, "nothing refused yet");
        note_panel_refused();
        assert_eq!(take_reason(), EmptyPickReason::PanelRefused);
        assert_eq!(
            take_reason(),
            EmptyPickReason::Cancelled,
            "the next empty answer is a person's cancel again",
        );
    }
}
