//! What `update_services_selection` (`../commands/services_menu.rs`) is handed.
//!
//! Types and nothing else: test builds on the other OSes compile this file too, for the
//! `bindings.ts` export (`ipc_stand_ins_test.rs`), so it can't name anything only macOS has.

use cmdr_listing::PaneSelection;

/// Where a pane's selected rows live.
///
/// Two shapes because Cmdr has two kinds of pane: one whose rows live in the
/// backend listing cache, and the search-results snapshot, whose rows don't.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SelectedRows {
    /// Backend row numbers into a cached listing (no `..` row), resolved on
    /// demand, and only while the listing is still at `sequence`, the revision the
    /// pane applied them in: a watcher insert renumbers rows, and the old numbers
    /// would hand a service the neighbor.
    Listing {
        listing_id: String,
        /// Backend rows, in the shape the frontend found shorter (`toBackendSelection`).
        selection: PaneSelection,
        include_hidden: bool,
        sequence: u64,
    },
    /// Paths by value. The search-results snapshot keeps its rows in the frontend
    /// and has no cached listing to index into.
    Paths { paths: Vec<String> },
}

/// The focused pane's answer to "what would a hand-off to macOS act on?".
///
/// `rows` is `None` when nothing is selected, which is the whole of Finder's rule:
/// with a selection, act on the selection; with none, act on the cursor row. The
/// frontend normalizes an empty selection to `None` so "selected nothing" can't be
/// spelled two ways here.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ServicesSelection {
    /// The cursor row, or empty when the pane has none a service could take: the
    /// `..` row, an empty folder, or a pane whose rows have no file behind them
    /// (a phone, an archive's insides, the host list).
    pub cursor_path: String,
    /// The selected rows, or `None` when the selection is empty.
    pub rows: Option<SelectedRows>,
}
