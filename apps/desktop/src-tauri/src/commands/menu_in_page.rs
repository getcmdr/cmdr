//! The right-click menus' in-page twin, where the platform's `contextMenus` convention is
//! `inPage` (Windows): one request naming which `show_*` menu (`menu.rs`) it stands in for, with
//! that command's arguments, answered with the rows a page draws, and a pick that names the menu
//! it came from. The facts are stashed through `menu.rs`'s own helpers, so a pick finds
//! `MenuState` exactly as a native pick does. `menu/DETAILS.md` § "Right-click menus a page
//! draws".

use cmdr_menu::context::ContextMenuShortcuts;
use cmdr_menu::context::file::{FileMenuFacts, TargetFacts, file_menu};
use cmdr_menu::context::popups::{function_key_bar_menu, header_sort_menu, queue_row_menu, tab_menu, viewer_text_menu};
use cmdr_menu::spec::Platform;
use tauri::{AppHandle, Manager, Window};

use super::menu::{
    MenuAnchor, PaneContextMenuFacts, breadcrumb_rows, image_index_menu_state, pane_facts, parent_row_rows,
    stash_file_context,
};
use crate::menu::{MenuState, SameKindTarget};

/// One right-click menu for a page to draw: the `show_*` command it stands in for, with that
/// command's own arguments (`menu` names which).
#[derive(Debug, serde::Deserialize, specta::Type)]
#[serde(tag = "menu", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum InPageContextMenuRequest {
    /// `show_file_context_menu`'s.
    File {
        path: String,
        filename: String,
        is_directory: bool,
        paths: Vec<String>,
        pane: PaneContextMenuFacts,
        target: crate::menu::ContextMenuTarget,
        shortcuts: ContextMenuShortcuts,
        anchor: Option<MenuAnchor>,
        /// The caller's live value, ❗ never the bar's debounced one (as `show_file_context_menu`).
        same_kind: Option<SameKindTarget>,
    },
    /// `show_breadcrumb_context_menu`'s.
    Breadcrumb {
        shortcuts: ContextMenuShortcuts,
        eject_volume_id: Option<String>,
        eject_volume_name: Option<String>,
        eject_volume_root: Option<String>,
        offer_eject_all: bool,
    },
    /// `show_parent_row_context_menu`'s.
    ParentRow {
        parent_path: String,
        anchor: Option<MenuAnchor>,
    },
    /// `show_tab_context_menu`'s.
    Tab {
        is_pinned: bool,
        can_close: bool,
        has_other_unpinned_tabs: bool,
    },
    /// `show_header_sort_menu`'s.
    HeaderSort {
        pane: crate::menu::PaneSide,
        requested: Option<cmdr_listing::SortColumn>,
        columns: Option<crate::menu::HeaderColumns>,
        anchor: Option<MenuAnchor>,
    },
    /// `show_function_key_bar_context_menu`'s (none).
    FunctionKeyBar,
    /// `show_viewer_context_menu`'s.
    Viewer { has_selection: bool },
    /// `show_queue_row_context_menu`'s.
    QueueRow {
        entries: Vec<crate::menu::QueueRowMenuEntry>,
        shortcuts: ContextMenuShortcuts,
    },
}

/// A right-click menu as a page draws it: its rows, where it opens when the caller named a point
/// (`None`: at the pointer), and the token a pick from it names.
#[derive(Debug, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct InPageContextMenu {
    pub token: u32,
    pub rows: Vec<cmdr_menu::page::Row>,
    pub anchor: Option<MenuAnchor>,
}

/// The in-page twin of every `show_*` popup command, where the platform's `contextMenus`
/// convention is `inPage` (Windows): stashes the same `MenuState` facts the native command does,
/// through the same helpers, and answers the rows to draw instead of popping a native menu up.
/// `menu/DETAILS.md` § "Right-click menus a page draws".
///
/// The file menu's OS-filled groups (Open with, Share, tags, the provider, Services) are left out,
/// as the browser demo leaves them out: they're macOS's, and macOS keeps native menus.
#[tauri::command]
#[specta::specta]
pub async fn open_context_menu_in_page(
    window: Window<tauri::Wry>,
    request: InPageContextMenuRequest,
) -> InPageContextMenu {
    let app = window.app_handle().clone();
    // Numbered before the slow slot read, so an ask a newer one overtook stashes nothing.
    let ask = crate::menu::page_context::begin_ask(&app.state::<MenuState<tauri::Wry>>());
    // Read before anything is stashed, so the stash and the rows stay one synchronous step.
    let mut slots = crate::menu::page_slots::read(file_rows(&request)).await;
    let state = app.state::<MenuState<tauri::Wry>>();
    if !crate::menu::page_context::is_newest_ask(&state, ask) {
        // The page draws only its newest answer (`popContextMenu`), so this one goes nowhere.
        return InPageContextMenu {
            token: 0,
            rows: Vec::new(),
            anchor: None,
        };
    }
    let none = ContextMenuShortcuts::default;
    let (rows, shortcuts, anchor) = match request {
        InPageContextMenuRequest::File {
            path,
            filename,
            is_directory,
            paths,
            pane,
            target,
            shortcuts,
            anchor,
            same_kind,
        } => {
            let context_paths = if paths.is_empty() { vec![path.clone()] } else { paths };
            let count = context_paths.len();
            stash_file_context(&state, &path, &filename, context_paths, pane.listing());
            let is_archive = !is_directory && cmdr_fs::archive_format::has_supported_archive_extension(&filename);
            let rule_app_name = if is_archive {
                crate::file_system::open_rules::host::rule_app_name_for(&filename)
            } else {
                None
            };
            let label_name = crate::menu::menu_label_name(&filename);
            let facts = FileMenuFacts {
                filename: &label_name,
                is_directory,
                is_archive,
                rule_app_name: rule_app_name.as_deref(),
                pane: pane_facts(&pane),
                image_index: image_index_menu_state(&path),
                target: TargetFacts {
                    count,
                    count_text: target.count_text.as_deref(),
                    size_text: target.size_text.as_deref(),
                    holds_archive: target.holds_archive,
                },
                same_kind: same_kind.as_ref(),
            };
            (file_menu(&facts, Platform::current()), shortcuts, anchor)
        }
        InPageContextMenuRequest::Breadcrumb {
            shortcuts,
            eject_volume_id,
            eject_volume_name,
            eject_volume_root,
            offer_eject_all,
        } => (
            breadcrumb_rows(
                &state,
                eject_volume_id,
                eject_volume_name,
                eject_volume_root,
                offer_eject_all,
            ),
            shortcuts,
            None,
        ),
        InPageContextMenuRequest::ParentRow { parent_path, anchor } => {
            (parent_row_rows(&state, parent_path), none(), anchor)
        }
        InPageContextMenuRequest::Tab {
            is_pinned,
            can_close,
            has_other_unpinned_tabs,
        } => (tab_menu(is_pinned, can_close, has_other_unpinned_tabs), none(), None),
        InPageContextMenuRequest::HeaderSort {
            pane,
            requested,
            columns,
            anchor,
        } => (header_sort_menu(pane, requested, columns), none(), anchor),
        InPageContextMenuRequest::FunctionKeyBar => (function_key_bar_menu(), none(), None),
        InPageContextMenuRequest::Viewer { has_selection } => {
            (viewer_text_menu(has_selection, Platform::current()), none(), None)
        }
        InPageContextMenuRequest::QueueRow { entries, shortcuts } => (queue_row_menu(&entries), shortcuts, None),
    };
    // ❌ No `focus_for_context_menu` here: a pick names its own window (`pick_context_menu_item`,
    // `PickWindow::Page`), so nothing needs focus moved, and a `set_focus` on a window without it
    // bounces focus out and back. That window `blur` can land after the page drew the menu, which
    // closes it on the spot (the page's menu closes on a window blur, as a native one does).
    // Regression anchor (#1546): the Linux lane's first right-click after a relaunch, on an X
    // session with no window manager, drew a menu that was gone before the test could see it.
    let (token, rows) =
        crate::menu::page_context::open(&state, &rows, &shortcuts, &mut |slot, live| slots.fill(slot, live));
    slots.keep(&state);
    InPageContextMenu { token, rows, anchor }
}

/// The rows a file menu acts on, for the slots a page fills; `None` for a folder and every
/// other menu.
fn file_rows(request: &InPageContextMenuRequest) -> Option<Vec<String>> {
    match request {
        InPageContextMenuRequest::File {
            path,
            paths,
            is_directory: false,
            ..
        } => Some(if paths.is_empty() {
            vec![path.clone()]
        } else {
            paths.clone()
        }),
        _ => None,
    }
}

/// A page's pick of `menu_id` from the right-click menu `open_context_menu_in_page` answered with
/// `token`: the handler a native pick reaches, or nothing when another menu has opened since.
#[tauri::command]
#[specta::specta]
pub fn pick_context_menu_item(
    app: AppHandle,
    window: tauri::WebviewWindow,
    token: u32,
    menu_id: String,
) -> crate::menu::page_context::ContextPickOutcome {
    crate::menu::page_context::pick(&app, token, &menu_id, window.label())
}
