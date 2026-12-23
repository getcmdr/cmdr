//! What the macOS Services menu acts on right now.
//!
//! AppKit asks two questions on the main thread, synchronously, with no chance to
//! await IPC: "have you got files?" while it validates the menu, and "hand them
//! over" when the user picks a service. So the answer has to be readable from a
//! lock the instant it's asked, which is what this module stores.
//!
//! The frontend pushes the CHEAP shape it already holds (a listing id plus a
//! `PaneSelection`: the selected rows, or "every row in a range except these" after
//! ⌘A), never the resolved paths: a select-all over a 500k-row folder, even with some
//! rows taken out since, is a range and an id here, against 500k strings across IPC. The paths are read out of the listing cache only when a service
//! actually asks, which happens once, at the click.
//!
//! Nothing here touches AppKit, so all of it is unit-testable.

use std::path::PathBuf;
use std::sync::RwLock;

use cmdr_fs::ignore_poison::RwLockIgnorePoison;
use cmdr_listing::PaneSelection;

/// A pane's rows (app text) as the native files a service receives as file URLs. A row with
/// no native file (a phone's, a server's) has nothing to hand over and drops out.
fn native_rows(rows: &[String]) -> Vec<PathBuf> {
    rows.iter().filter_map(|row| crate::app_text::native(row)).collect()
}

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

/// The live answer, replaced wholesale on every push.
///
/// A value store in the `ignore_poison` sense (one field pair, well-formed after
/// any single write), so a panic elsewhere costs at most a stale selection rather
/// than the app.
static SELECTION: RwLock<Option<ServicesSelection>> = RwLock::new(None);

/// What the user right-clicked, while a context menu carrying the Services submenu
/// is on screen. Empty at every other moment.
///
/// A context menu asks a different question than the menu bar does: Cmdr follows
/// Finder in acting on the right-clicked row ALONE when that row isn't part of the
/// selection, so the pane selection is the wrong answer for as long as the menu is
/// up. Resolved paths rather than indices, because the frontend has already resolved
/// them to build the menu (`MenuState.context.paths`).
static CONTEXT_TARGET: RwLock<Option<Vec<PathBuf>>> = RwLock::new(None);

/// Replaces what the Services menu acts on. Called from the IPC push.
pub fn set(mut selection: ServicesSelection) {
    // Normalized once here, so the click-time expansion can trust the lists.
    if let Some(SelectedRows::Listing { selection: rows, .. }) = selection.rows.as_mut() {
        *rows = std::mem::take(rows).normalized();
    }
    *SELECTION.write_ignore_poison() = Some(selection);
}

/// Points the Services submenu at the right-clicked row(s) for as long as a context
/// menu is up. Paired with [`clear_context_target`] by `menu::services_context`'s
/// `ServicesLoan`, which owns the pairing so no path can leave it set.
pub fn set_context_target(paths: Vec<PathBuf>) {
    *CONTEXT_TARGET.write_ignore_poison() = (!paths.is_empty()).then_some(paths);
}

/// Hands the Services menu back to the pane selection.
pub fn clear_context_target() {
    *CONTEXT_TARGET.write_ignore_poison() = None;
}

fn context_target() -> Option<Vec<PathBuf>> {
    CONTEXT_TARGET.read_ignore_poison().clone()
}

/// Whether a file context menu is up right now, pointing the Services menu at its rows.
pub fn has_context_target() -> bool {
    CONTEXT_TARGET.read_ignore_poison().is_some()
}

/// Whether there is anything at all to hand a service.
///
/// Deliberately optimistic: it answers from the SHAPE of the selection without
/// touching the listing cache, because it runs inside AppKit's menu validation and
/// is asked once per registered send type. A selection whose rows have moved
/// still says yes here and writes nothing later, which the user sees as a
/// service that did nothing rather than a menu that flickers.
pub fn has_anything() -> bool {
    if context_target().is_some() {
        return true;
    }
    let guard = SELECTION.read_ignore_poison();
    guard
        .as_ref()
        .is_some_and(|selection| selection.rows.is_some() || !selection.cursor_path.is_empty())
}

/// The paths a service should receive, with Finder's rule applied.
pub fn resolve() -> Vec<PathBuf> {
    let context_target = context_target();
    let selection = SELECTION.read_ignore_poison().clone();
    resolve_target(context_target.as_deref(), selection.as_ref(), |rows| match rows {
        SelectedRows::Listing {
            listing_id,
            selection,
            include_hidden,
            sequence,
        } => {
            // Expanded only here, at the click: the service needs every selected path anyway.
            let rows = selection.to_indices();
            crate::listing_host::listings()
                .selection_snapshot(
                    &cmdr_listing::ListingId::from_wire(listing_id.as_str()),
                    *include_hidden,
                    &rows,
                    *sequence,
                )
                .map(|snapshot| native_rows(&snapshot.paths))
                .unwrap_or_default()
        }
        SelectedRows::Paths { paths } => native_rows(paths),
    })
}

/// The right-clicked row wins while a context menu is up; otherwise Finder's rule
/// over the pane selection.
///
/// Split from [`resolve_with`] so both halves are testable without globals, and
/// because the override is a different question, not another fallback: it REPLACES
/// the selection rather than standing in for a missing one.
fn resolve_target(
    context_target: Option<&[PathBuf]>,
    selection: Option<&ServicesSelection>,
    resolve_rows: impl Fn(&SelectedRows) -> Vec<PathBuf>,
) -> Vec<PathBuf> {
    if let Some(paths) = context_target.filter(|paths| !paths.is_empty()) {
        return paths.to_vec();
    }
    let Some(selection) = selection else { return Vec::new() };
    resolve_with(selection, resolve_rows)
}

/// Finder's rule, with the listing lookup handed in so it can be tested without a
/// listing cache: a selection wins, and the cursor row is the fallback only when
/// nothing is selected. A selection that resolves to nothing (its rows moved, or
/// its listing is gone) hands over nothing: the cursor row would be a file the
/// user didn't pick.
fn resolve_with(selection: &ServicesSelection, resolve_rows: impl Fn(&SelectedRows) -> Vec<PathBuf>) -> Vec<PathBuf> {
    if let Some(rows) = selection.rows.as_ref() {
        return resolve_rows(rows);
    }
    if selection.cursor_path.is_empty() {
        return Vec::new();
    }
    native_rows(std::slice::from_ref(&selection.cursor_path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;

    /// `SELECTION` and `CONTEXT_TARGET` are process-global, so the tests that write
    /// them can't run beside each other. The pure-function tests need no lock.
    static TEST_LOCK: StdMutex<()> = StdMutex::new(());

    fn listing(indices: &[usize]) -> SelectedRows {
        SelectedRows::Listing {
            listing_id: "listing-1".to_string(),
            selection: PaneSelection::rows(indices.iter().copied()),
            include_hidden: false,
            sequence: 0,
        }
    }

    /// Stands in for the listing cache: index N becomes `/dir/N.txt`.
    fn fake_listing(rows: &SelectedRows) -> Vec<PathBuf> {
        match rows {
            SelectedRows::Listing { selection, .. } => selection
                .to_indices()
                .into_iter()
                .map(|i| PathBuf::from(format!("/dir/{i}.txt")))
                .collect(),
            SelectedRows::Paths { paths } => native_rows(paths),
        }
    }

    #[test]
    fn a_select_all_minus_a_row_travels_as_a_range_and_lands_normalized() {
        // ⌘A, then one row deselected: the push carries the range and one exception, and the
        // store normalizes it so the click-time expansion can trust the lists (#1969).
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let payload = r#"{"cursorPath":"","rows":{"kind":"listing","listingId":"l","selection":{"kind":"range","start":0,"end":200000,"except":[7,3,3]},"includeHidden":false,"sequence":4}}"#;
        let pushed: ServicesSelection = serde_json::from_str(payload).unwrap();
        set(pushed);
        let stored = SELECTION.read_ignore_poison().clone().unwrap();
        let Some(SelectedRows::Listing { selection, .. }) = stored.rows else {
            panic!("a listing selection")
        };
        assert_eq!(
            selection,
            PaneSelection::Range {
                start: 0,
                end: 200_000,
                except: vec![3, 7]
            }
        );
        assert_eq!(selection.len(), 199_998);
        set(ServicesSelection::default());
    }

    #[test]
    fn a_selection_wins_over_the_cursor_row() {
        let selection = ServicesSelection {
            cursor_path: "/dir/cursor.txt".to_string(),
            rows: Some(listing(&[3, 7])),
        };
        assert_eq!(
            resolve_with(&selection, fake_listing),
            vec![PathBuf::from("/dir/3.txt"), PathBuf::from("/dir/7.txt")]
        );
    }

    #[test]
    fn with_nothing_selected_the_cursor_row_is_what_a_service_gets() {
        // Finder's rule, and the one Cmdr's own context menu already follows
        // (`snapshot-context-menu.ts`): no selection means "act on the row I'm on".
        let selection = ServicesSelection {
            cursor_path: "/dir/cursor.txt".to_string(),
            rows: None,
        };
        assert_eq!(
            resolve_with(&selection, fake_listing),
            vec![PathBuf::from("/dir/cursor.txt")]
        );
    }

    #[test]
    fn a_pane_with_neither_hands_over_nothing() {
        // A pane whose rows have no file behind them pushes both fields empty, and
        // the Services menu must then look exactly as it did before this feature.
        assert!(resolve_with(&ServicesSelection::default(), fake_listing).is_empty());
    }

    #[test]
    fn a_selection_on_rows_that_moved_hands_over_nothing_rather_than_the_cursor() {
        // A watcher insert between the push and the click renumbers the rows, and
        // the listing gone under a navigation is no better: the selected rows then
        // resolve to nothing. The cursor row is NOT the same answer here, it's a
        // file the user didn't pick, so the service gets nothing.
        let selection = ServicesSelection {
            cursor_path: "/dir/cursor.txt".to_string(),
            rows: Some(listing(&[1])),
        };
        assert!(resolve_with(&selection, |_| Vec::new()).is_empty());
    }

    #[test]
    fn a_snapshot_pane_carries_its_paths_by_value() {
        // The search-results pane has no listing id, so its rows can only travel
        // as paths. Same rule, other shape.
        let selection = ServicesSelection {
            cursor_path: "/elsewhere/cursor.txt".to_string(),
            rows: Some(SelectedRows::Paths {
                paths: vec!["/a/one.txt".to_string(), "/b/two.txt".to_string()],
            }),
        };
        assert_eq!(
            resolve_with(&selection, fake_listing),
            vec![PathBuf::from("/a/one.txt"), PathBuf::from("/b/two.txt")]
        );
    }

    #[test]
    fn a_right_clicked_target_wins_over_the_pane_selection() {
        // The context menu's Services submenu must act on the row the user
        // right-clicked. Right-clicking a row that ISN'T in the selection is the case
        // that matters: without the override the user would AirDrop the selection and
        // not the file they aimed at.
        let selection = ServicesSelection {
            cursor_path: "/dir/cursor.txt".to_string(),
            rows: Some(listing(&[3, 7])),
        };
        let right_clicked = [PathBuf::from("/dir/aimed-at.txt")];
        assert_eq!(
            resolve_target(Some(&right_clicked), Some(&selection), fake_listing),
            vec![PathBuf::from("/dir/aimed-at.txt")]
        );
    }

    #[test]
    fn with_no_context_menu_up_the_pane_selection_is_what_a_service_gets() {
        // The app menu's Services keeps Finder's rule; the override only exists while a
        // context menu carrying the submenu is on screen.
        let selection = ServicesSelection {
            cursor_path: "/dir/cursor.txt".to_string(),
            rows: Some(listing(&[3])),
        };
        assert_eq!(
            resolve_target(None, Some(&selection), fake_listing),
            vec![PathBuf::from("/dir/3.txt")]
        );
    }

    #[test]
    fn a_right_clicked_target_is_enough_on_its_own() {
        // A pane that pushed nothing (its rows have no file behind them) can still have
        // been right-clicked on a real file, and the shape test has to say yes then, or
        // AppKit never asks for the paths at all.
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set_context_target(vec![PathBuf::from("/dir/aimed-at.txt")]);
        set(ServicesSelection::default());
        assert!(has_anything());
        assert_eq!(resolve(), vec![PathBuf::from("/dir/aimed-at.txt")]);
        clear_context_target();
        assert!(!has_anything());
    }

    #[test]
    fn the_shape_test_says_yes_for_a_cursor_alone_and_no_for_an_empty_pane() {
        // `has_anything` runs inside AppKit's menu validation and must not read the
        // listing cache, so it answers from the shape. Both halves pinned.
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_context_target();
        set(ServicesSelection::default());
        assert!(!has_anything());
        set(ServicesSelection {
            cursor_path: "/dir/cursor.txt".to_string(),
            rows: None,
        });
        assert!(has_anything());
    }
}
