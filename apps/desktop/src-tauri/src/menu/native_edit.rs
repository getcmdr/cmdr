//! The native text-editing selector behind an Edit row: which menu ids forward one, in both bars, and
//! which one the viewer page asks for. `edit_road.rs` decides when a row takes it.

use crate::window_events::ViewerEditActionKind;

use super::{
    EDIT_COPY_ID, EDIT_CUT_ID, EDIT_PASTE_ID, EDIT_UNDO_ID, SELECT_ALL_ID, VIEWER_EDIT_CUT_ID, VIEWER_EDIT_PASTE_ID,
};

/// A native text-editing selector a Custom menu item forwards to the first responder.
///
/// A typed variant rather than the selector's name as a string, so the id → selector decision
/// can be tested on every platform while `sel!` stays macOS-only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NativeEditSelector {
    Undo,
    Cut,
    Copy,
    Paste,
    SelectAll,
}

/// The native selector menu item `menu_id` forwards, or `None` when it forwards none.
///
/// Both bars are in here. The main bar's Edit / Select items take this lane only outside the
/// main window (`handle_menu_event`), while the viewer bar's Cut and Paste always do: the
/// viewer's search box is the only editable field in that window. ❗ The viewer bar's Copy and
/// Select all are deliberately absent — they act on the viewer's own offset-based selection,
/// which no native selector can reach (`viewer_edit_action_for`).
pub(crate) fn native_edit_selector_for(menu_id: &str) -> Option<NativeEditSelector> {
    match menu_id {
        EDIT_UNDO_ID => Some(NativeEditSelector::Undo),
        EDIT_CUT_ID | VIEWER_EDIT_CUT_ID => Some(NativeEditSelector::Cut),
        EDIT_COPY_ID => Some(NativeEditSelector::Copy),
        EDIT_PASTE_ID | VIEWER_EDIT_PASTE_ID => Some(NativeEditSelector::Paste),
        SELECT_ALL_ID => Some(NativeEditSelector::SelectAll),
        _ => None,
    }
}

/// The native selector the viewer page asks for when the view on screen keeps its selection
/// where only the responder chain reaches it: the PDF embed (`viewer_forward_edit_action_to_page`).
pub(crate) fn native_edit_selector_for_viewer_page(action: ViewerEditActionKind) -> NativeEditSelector {
    match action {
        ViewerEditActionKind::Copy => NativeEditSelector::Copy,
        ViewerEditActionKind::SelectAll => NativeEditSelector::SelectAll,
    }
}

#[cfg(test)]
mod native_edit_selector_tests {
    use super::*;
    use crate::menu::{VIEWER_EDIT_COPY_ID, VIEWER_SELECT_ALL_ID, VIEWER_WORD_WRAP_ID};

    /// The guarantee the viewer's Cut and Paste exist for: whatever else changes about them,
    /// the click still ends as `cut:` / `paste:` on the first responder, which is the search
    /// box. Trimming these two once left ⌘X / ⌘V dead in the viewer's search field.
    #[test]
    fn the_viewer_bars_cut_and_paste_forward_the_native_selector() {
        assert_eq!(
            native_edit_selector_for(VIEWER_EDIT_CUT_ID),
            Some(NativeEditSelector::Cut)
        );
        assert_eq!(
            native_edit_selector_for(VIEWER_EDIT_PASTE_ID),
            Some(NativeEditSelector::Paste)
        );
    }

    #[test]
    fn the_main_bars_four_edit_items_keep_their_selectors() {
        assert_eq!(native_edit_selector_for(EDIT_CUT_ID), Some(NativeEditSelector::Cut));
        assert_eq!(native_edit_selector_for(EDIT_COPY_ID), Some(NativeEditSelector::Copy));
        assert_eq!(native_edit_selector_for(EDIT_PASTE_ID), Some(NativeEditSelector::Paste));
        assert_eq!(
            native_edit_selector_for(SELECT_ALL_ID),
            Some(NativeEditSelector::SelectAll)
        );
    }

    /// The PDF view's Copy and Select all go native: its text lives in the embed, which only
    /// the responder chain reaches, and a Copy anywhere else would miss it.
    #[test]
    fn the_viewer_pages_pdf_copy_and_select_all_map_to_the_native_pair() {
        assert_eq!(
            native_edit_selector_for_viewer_page(ViewerEditActionKind::Copy),
            NativeEditSelector::Copy
        );
        assert_eq!(
            native_edit_selector_for_viewer_page(ViewerEditActionKind::SelectAll),
            NativeEditSelector::SelectAll
        );
    }

    /// ❗ The viewer's Copy and Select all act on its own offset-based selection, which lives
    /// outside the DOM the responder chain reaches. A native selector would land on the status
    /// bar instead, which is the bug `viewer_edit_action_for` exists to avoid.
    #[test]
    fn the_viewer_bars_copy_and_select_all_forward_nothing() {
        assert_eq!(native_edit_selector_for(VIEWER_EDIT_COPY_ID), None);
        assert_eq!(native_edit_selector_for(VIEWER_SELECT_ALL_ID), None);
        assert_eq!(native_edit_selector_for(VIEWER_WORD_WRAP_ID), None);
        assert_eq!(native_edit_selector_for("unknown_id"), None);
    }
}
