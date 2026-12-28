//! Application menu configuration.
//!
//! ## File layout
//!
//! - `mod.rs` (this file): shared types (`MenuState`, `MenuItems`, `MenuItemEntry`, `MenuContext`,
//!   `VolumeRowMenuContext`).
//! - The bar as data lives in `cmdr-menu` (`crates/cmdr-menu/CLAUDE.md`): the item ids and the
//!   command map (glob-re-exported here), `MENU_BAR` and its vocabulary (reachable here as
//!   `menu_bar` / `menu_spec`), the enabled-state fold, and what a click asks for.
//!   `menu_bar_builder.rs` builds it on macOS (`build_menu`); elsewhere the page draws it
//!   (`page_bar.rs`).
//! - Every context menu is data too, in `cmdr_menu::context` (rows, ids, labels, enabled state,
//!   accelerator sources, and what a pick asks for). `context_rows.rs` builds any of them
//!   (`build_popup`); `file_context_menu.rs` builds the file one, filling its macOS slots. Its
//!   macOS `FileContextInfo` is `context_menu_facts.rs`'s.
//! - `menu_items.rs`: the crate's labels resolved in the native language (`pin_tab_label`,
//!   `same_kind_menu_label`, `undo_trash_menu_label`), and `detach_word_for_volume_id`.
//! - `menu_structure.rs` (macOS): the viewer window's native menu bar. Elsewhere the viewer page
//!   draws its own (`get_viewer_menu_bar`).
//! - `header_sort_menu.rs`: the header popup's pick events (`DateSortMenuPick`, `FolderSortMenuPick`, `FullColumnsPick`).
//! - `item_states.rs`: `apply_menu_item_states` (the single writer of every main-menu item's
//!   enabled state, over `cmdr_menu::enabled`), `set_menu_context`, and the macOS app-menu-bar swap
//!   between main and viewer.
//! - `menu_handlers.rs`: `handle_menu_event`, the `.on_menu_event` dispatcher wired into the Tauri
//!   builder.
//! - `edit_road.rs`: where an Edit row's pick goes, over `native_edit.rs`, the row-to-selector map.
//! - `macos_passes.rs` (macOS): what the app asks of AppKit for the installed bar: the passes, on the
//!   main thread or hopping there from a command, and an Edit row's selector.
//! - `accelerators.rs`: `frontend_shortcut_to_accelerator` (the
//!   crate's conversions for this platform), and `update_menu_item_accelerator` (swapping one on a
//!   live item).
//! - `view_mode_items.rs`: keeping the per-pane view-mode items in step, via a full
//!   `rebuild_view_mode_items` or a cheap `sync_view_mode_check_states`.
//! - `sort_checks.rs`: writes View > Sort by's checkmarks from the crate's `sort_check_states`, and its
//!   folder-sort row's label.
//! - `macos_appkit.rs`: the objc2 passes that fix the built menu bar up (`cleanup_macos_menus`,
//!   `set_macos_menu_icons`), plus the `MENU_BAR_ICONS` table.
//! - `display_accelerators.rs` (macOS): the third such pass, drawing the shortcuts a menu item can
//!   only SHOW as a right-aligned, dimmed run on its attributed title.
//! - `context_menu_facts.rs` (macOS): the file context menu's slow facts (tags, Drive, File
//!   Provider, "Open with", Share, iCloud status), gathered off the main thread under a grace
//!   period. `context_menu_live.rs` fills in the ones that answered after the menu went up.
//! - `context_menu_slots.rs` (macOS): the parts a builder makes for a fact still out (`Placeheld`
//!   submenus, `SlotGroup` rows), and `find_title_run`, which finds rows in the live menu by title.
//! - `open_with/` (macOS and Windows): "Open with", a pick and each OS's submenu. `page_slots/`: a page menu's OS-filled slots.
//! - `context_menu_icons.rs` (macOS): every image on right-click items (SF Symbols, provider
//!   logos, app icons, share icons, tag circles), which needs the tracking notification because
//!   Tauri exposes no `NSMenu` for a context menu.
//! - `provider_logos.rs` (macOS): which File Provider's logo is which, by app bundle ID.
//! - `context_menu_header.rs`: the right-click menu's first line, naming what it will act on, plus
//!   the macOS pass that makes it read as a header rather than a greyed-out command.
//! - `tag_row/`: the right-click menu's Finder tag colors as one row of circles (macOS), installed
//!   over the seven plain tag items when the menu starts tracking. `tag_icons.rs` draws those
//!   items' fallback bitmaps.

mod accelerators;
#[cfg(target_os = "macos")]
pub mod context_menu_facts;
mod context_menu_header;
#[cfg(target_os = "macos")]
mod context_menu_icons;
#[cfg(target_os = "macos")]
mod context_menu_live;
#[cfg(target_os = "macos")]
mod context_menu_slots;
mod context_rows;
#[cfg(target_os = "macos")]
mod display_accelerators;
mod edit_road;
mod file_context_menu;
#[cfg(target_os = "macos")]
mod file_provider_items;
mod focused_field_edit;
mod header_sort_menu;
mod hidden_files;
pub mod install;
mod item_states;
// `pub(crate)` for one helper: `dock::menu` builds its own `NSMenu` by hand (Tauri
// exposes none) and puts SF Symbols on it with `set_sf_symbol`, so the same glyph
// rules cover the menu bar and the Dock tile menu. Everything else here stays internal.
#[cfg(target_os = "macos")]
pub(crate) mod macos_appkit;
#[cfg(target_os = "macos")]
mod macos_passes;
mod menu_bar_builder;
mod menu_handlers;
mod menu_items;
// The viewer's native bar: macOS only (the file says so itself); elsewhere the viewer page draws it.
mod menu_structure;
mod native_edit;
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub mod open_with;
pub(crate) mod page_bar;
pub(crate) mod page_context;
pub(crate) mod page_slots;
pub(crate) mod pane_open_with;
#[cfg(target_os = "macos")]
mod provider_logos;
mod rebuild;
#[cfg(target_os = "macos")]
mod services_context;
#[cfg(target_os = "macos")]
pub mod share_submenu;
mod sort_checks;
#[cfg(target_os = "macos")]
mod tag_icons;
mod tag_row;
mod view_mode_items;

#[cfg(test)]
mod capability_rows_test;
#[cfg(test)]
mod file_context_menu_test;

use cmdr_fs::volume::VolumeId;
use std::collections::{HashMap, HashSet};

// The bar as data, under the names the rest of this module has always used for it.
use cmdr_menu::bar as menu_bar;
use cmdr_menu::spec as menu_spec;

use self::menu_spec::{Platform, display_accelerator_label};
use crate::ignore_poison::IgnorePoison as _;
use cmdr_menu::columns::{FullColumn, FullColumnSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8};
use std::sync::{Mutex, OnceLock};
use tauri::{
    AppHandle, Runtime,
    menu::{CheckMenuItem, Menu, MenuItem, Submenu},
};

// Re-export the public API consumed from outside the menu module.
// All menu item ID constants and the ID ↔ command-registry mapping functions live in
// `cmdr_menu::ids`; the glob keeps every existing `crate::menu::…` / `super::…` import path valid.
pub use accelerators::{frontend_shortcut_to_accelerator, rebound_bar_key, update_menu_item_accelerator};
pub use cmdr_menu::context::ContextMenuShortcuts;
pub use cmdr_menu::context::image_index::ImageIndexMenuState;
pub use cmdr_menu::context::popups::QueueRowMenuEntry;
pub use cmdr_menu::ids::*;
pub use cmdr_menu::sort::RequestedSort;
pub use cmdr_menu::spec::ViewMode;
pub use context_menu_header::ContextMenuTarget;
#[cfg(target_os = "macos")]
pub use context_menu_header::lend_context_menu_header;
#[cfg(target_os = "macos")]
pub use context_menu_icons::lend_context_menu_icons;
#[cfg(target_os = "macos")]
pub use context_menu_live::{late_sink, lend_live_menu, next_generation};
pub use context_rows::build_popup;
pub use header_sort_menu::{
    DateSortMenuPick, FolderSortMenuPick, FolderSortPick, FullColumnsPick, HeaderColumns, PaneSide,
};
// On macOS the command builds its `FileContextInfo` through `context_menu_facts`, never by name.
#[cfg(not(target_os = "macos"))]
pub use file_context_menu::FileContextInfo;
pub use file_context_menu::{build_context_menu, menu_label_name};
pub(crate) use hidden_files::toggle_hidden_files;
pub(crate) use item_states::{apply_menu_item_states, set_menu_context};
#[cfg(target_os = "macos")]
pub(crate) use item_states::{note_viewer_search_focus, swap_to_main_menu, swap_to_viewer_menu};
#[cfg(target_os = "macos")]
pub(crate) use macos_passes::{
    cleanup_macos_menus, cleanup_macos_menus_from_command, send_native_edit_selector, set_display_accelerators,
    set_display_accelerators_from_command, set_macos_menu_icons, set_macos_menu_icons_from_command,
};
pub use menu_bar_builder::build_menu;
pub use menu_handlers::handle_menu_event;
pub(crate) use menu_items::{DetachWord, detach_word_for_volume_id};
pub use menu_items::{
    SameKindTarget, TrashUndoTarget, folder_sort_pin_label, pin_tab_label, same_kind_menu_label, undo_trash_menu_label,
};
pub(crate) use native_edit::native_edit_selector_for_viewer_page;
pub use rebuild::rebuild_menu_bar;
#[cfg(target_os = "macos")]
pub use services_context::lend_services_menu;
pub(crate) use sort_checks::{sync_folder_sort_pin_label, sync_sort_check_states};
#[cfg(target_os = "macos")]
pub use tag_row::lend_tag_row;
pub use view_mode_items::{rebuild_view_mode_items, sync_view_mode_check_states};

/// `settings-changed`: a CheckMenuItem toggle (currently only "Show hidden
/// files") flipped a setting from the native menu. The menu click is the
/// authoritative state change (see `menu/CLAUDE.md`), so the FE writes the new
/// value into `listing.showHiddenFiles` rather than re-toggling. Also emitted
/// from `menu/hidden_files.rs` when the `toggle_hidden_files` IPC (the MCP
/// `toggle_hidden` tool) flips the same item.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct SettingsChanged {
    pub show_hidden_files: bool,
}

/// `view-mode-changed`: a per-pane view-mode CheckMenuItem (Full / Brief)
/// flipped from the native menu. Carries the target pane so the FE updates that
/// pane's mode without changing focus. `mode` is `"full"` / `"brief"`, `pane`
/// is `"left"` / `"right"`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct ViewModeChanged {
    pub mode: String,
    pub pane: String,
}

/// `menu-sort`: a Sort-by menu item (column or order) clicked. `action` is
/// `"sortBy"` (then `value` is a column name) or `"sortOrder"` (then `value` is
/// `"asc"` / `"desc"`). The FE has a dedicated listener that maps this onto a
/// focused-pane `sort.*` command.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct MenuSort {
    pub action: String,
    pub value: String,
}

/// `media-index-folder-exclusion`: a folder's "Don't index images in this folder" /
/// "Index images here again" context-menu item was clicked. Carries the right-clicked
/// folder's absolute path and the target state. The FE listens and drives its persist +
/// live-apply path (`mediaIndex.excludedFolders` + `media_index_set_excluded_folder`),
/// so the setting survives a restart (the native menu can't write the FE settings
/// store). Emitted `emit_to("main")`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct MediaIndexFolderExclusion {
    pub folder: String,
    pub excluded: bool,
}

/// `media-index-folder-choice`: a folder's "Add to indexed folders" / "Remove from
/// indexed folders" context-menu item was clicked. Carries the right-clicked folder's
/// absolute path and the target membership. The FE listens and drives its persist +
/// live-apply path (`mediaIndex.alwaysIndexFolders` + `media_index_set_always_index_folder`,
/// which kicks a pass on an add), so the choice survives a restart (the native menu can't
/// write the FE settings store). Emitted `emit_to("main")`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct MediaIndexFolderChoice {
    pub folder: String,
    pub chosen: bool,
}

/// Which app-level menu is currently installed on macOS.
///
/// macOS has a single app-level menu bar (no per-window menus, see tauri-apps/tauri#5768), so we
/// swap the whole bar via `app.set_menu()` when windows gain focus. This tracker lets
/// `activate_window_menu` skip redundant swaps (main→main, viewer→viewer). Settings / Debug reuse
/// the main menu (with items disabled), so they map to `Main` too.
#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ActiveMenuKind {
    #[default]
    Main,
    Viewer,
}

/// Context for the current menu selection.
#[derive(Clone, Default)]
pub struct MenuContext {
    /// The right-clicked file's path (the "primary" file, used for single-file actions
    /// like "Copy 'filename'", Get info, Quick look).
    pub path: String,
    pub filename: String,
    /// All paths the menu's actions should affect. For a right-click on a non-selected
    /// file, this is just `[path]`. For a right-click on a file that's part of a
    /// multi-selection, this is the full selection. Used by "Open with" launches and
    /// by cloud actions when the user wants the action to apply across all selected
    /// files.
    pub paths: Vec<String>,
    /// Map of bundle ID → app path for the most-recent "Open with" submenu. Populated
    /// when the context menu is built; consumed when the user clicks an
    /// `open-with:<bundle-id>` item. On Windows the key and the path are both the Shell
    /// handler's id, filled by the page's menu (`menu/page_slots/`).
    pub open_with_apps: HashMap<String, PathBuf>,
    /// What the most recent file context menu's other clicks resolve through: its File
    /// Provider actions and its "Send to" apps (`context_menu_facts::ClickTargets`).
    #[cfg(target_os = "macos")]
    pub macos: context_menu_facts::ClickTargets,
    /// The focused pane's `listing_id` at the time the menu was shown, so a
    /// `tag-color:N` click can refresh that listing's cache after writing tags, and
    /// an "Open with" click can ask the listing's volume whether other apps can open
    /// its paths. `None` when the caller has no listing (the tag still writes to disk,
    /// and the launch goes ahead).
    pub listing_id: Option<cmdr_listing::ListingId>,
}

/// The breadcrumb menu's Eject target (stored so on_menu_event can emit it): the volume's id +
/// name, and the root the pane showed it at. Populated by `show_breadcrumb_context_menu`.
#[derive(Clone, Default)]
pub struct VolumeRowMenuContext {
    pub volume_id: Option<VolumeId>,
    pub volume_name: String,
    pub volume_root: Option<String>,
}

/// A tracked menu-bar item: a command item, or a check item that also takes a custom shortcut
/// (View > Sort by's four bound columns).
///
/// Two kinds, so `update_menu_item_accelerator` can recreate the SAME kind: a check item swapped
/// for a plain one would silently lose its checkmark on the first rebind.
pub enum TrackedItem<R: Runtime> {
    Plain(MenuItem<R>),
    Check(CheckMenuItem<R>),
}

// By hand: a derive would ask `R: Clone`, which no runtime is. The handles are reference-counted.
impl<R: Runtime> Clone for TrackedItem<R> {
    fn clone(&self) -> Self {
        match self {
            Self::Plain(item) => Self::Plain(item.clone()),
            Self::Check(item) => Self::Check(item.clone()),
        }
    }
}

impl<R: Runtime> TrackedItem<R> {
    pub fn is_enabled(&self) -> tauri::Result<bool> {
        match self {
            Self::Plain(item) => item.is_enabled(),
            Self::Check(item) => item.is_enabled(),
        }
    }

    pub fn set_enabled(&self, enabled: bool) -> tauri::Result<()> {
        match self {
            Self::Plain(item) => item.set_enabled(enabled),
            Self::Check(item) => item.set_enabled(enabled),
        }
    }

    pub fn set_text(&self, text: impl AsRef<str>) -> tauri::Result<()> {
        match self {
            Self::Plain(item) => item.set_text(text),
            Self::Check(item) => item.set_text(text),
        }
    }

    /// The item as its submenu holds it, for `Submenu::remove` / `insert`.
    pub fn as_menu_item(&self) -> &dyn tauri::menu::IsMenuItem<R> {
        match self {
            Self::Plain(item) => item,
            Self::Check(item) => item,
        }
    }
}

/// A menu item tracked for accelerator updates, with its parent submenu and position.
pub struct MenuItemEntry<R: Runtime> {
    pub item: TrackedItem<R>,
    pub submenu: Submenu<R>,
    pub position: usize,
    /// The item's label WITHOUT any display-only accelerator spelled into it. ❗ Kept separately because `item.text()` is the built label, which on Linux ends
    /// in ` (⇧8)`: recreating the item from that would stack a second shortcut on the end
    /// every time the user rebinds. `update_menu_item_accelerator` composes from here.
    pub label: String,
}

/// Puts the live words on the "Install “cmdr” command" item, which every bar build starts on its
/// install wording. Returns at once; the filesystem is read elsewhere.
pub(crate) type CommandLabelRefresh<R> = fn(&AppHandle<R>);

/// Stores references to menu items and current context.
pub struct MenuState<R: Runtime> {
    /// Handed over by `install::at_startup` where a native bar is built.
    pub(crate) command_label_refresh: OnceLock<CommandLabelRefresh<R>>,
    pub show_hidden_files: Mutex<Option<CheckMenuItem<R>>>,
    /// Per-pane view mode CheckMenuItems. Both pairs always exist; only the active
    /// pane's pair carries keyboard accelerators. See `rebuild_view_mode_items`.
    pub view_mode_full_left: Mutex<Option<CheckMenuItem<R>>>,
    pub view_mode_brief_left: Mutex<Option<CheckMenuItem<R>>>,
    pub view_mode_full_right: Mutex<Option<CheckMenuItem<R>>>,
    pub view_mode_brief_right: Mutex<Option<CheckMenuItem<R>>>,
    pub context: Mutex<MenuContext>,
    /// Whether the user already had a licence key when the bar was last built,
    /// which decides between the "See license details" and "Enter license key…"
    /// wording. Cached so `rebuild_menu_bar` can put the same label back without
    /// a second licence lookup (which isn't generic over the runtime).
    pub has_existing_license: AtomicBool,
    /// Whether the main file explorer owns the menu right now (`activate_window_menu`).
    /// Stored so the operation-item state can be recomputed from BOTH inputs; without
    /// it, a focus round-trip through Settings would re-enable Copy while a dialog is
    /// still up, since `set_menu_context` enables every explorer item.
    pub explorer_menu_active: AtomicBool,
    /// Whether the main window currently refuses to START a file operation: a dialog
    /// is up, or the Ask Cmdr composer has focus. Pushed by the frontend
    /// (`routes/(main)/menu-operation-gate.svelte.ts`), which is the only writer.
    ///
    /// ⚠️ Greying items is CHROME. A disabled item's accelerator still fires, so this
    /// is never the guard: the refusals in `cmdr-tools`, `pane/file-operations/operation-start-gate.ts`,
    /// and `pane/dialogs/dialog-state.svelte.ts` are.
    pub file_operations_blocked: AtomicBool,
    /// The frontend commands that mean nothing where the FOCUSED PANE is (its volume or place):
    /// "Open terminal here" on a phone, "Change attributes" on a drive that keeps no permissions.
    /// Pushed by `set_commands_unavailable_here`, whose only writer is
    /// `lib/file-explorer/pane/volume/focused-pane-availability.svelte.ts`. Stored for the same
    /// reason as `file_operations_blocked`: `set_menu_context` enables every explorer item, so the
    /// verdict has to be re-appliable after a focus round-trip or a menu-bar rebuild. Starts empty,
    /// matching the items as they're built.
    pub commands_unavailable_here: Mutex<HashSet<String>>,
    /// Per-pane submenus that hold the Full/Brief CheckMenuItems. The View submenu
    /// itself just nests these two (`Left pane >` and `Right pane >`).
    /// Each pane's Full item is at position 0, Brief at position 1.
    pub view_left_pane_submenu: Mutex<Option<Submenu<R>>>,
    pub view_right_pane_submenu: Mutex<Option<Submenu<R>>>,
    /// Cached state used by `rebuild_view_mode_items` to know which side gets the accelerator
    /// and what each side's checked state should be. Frontend pushes updates via
    /// `update_view_mode_menu`. Defaults: active = left, both modes = brief.
    pub view_mode_active_pane: Mutex<String>,
    pub view_mode_left: Mutex<ViewMode>,
    pub view_mode_right: Mutex<ViewMode>,
    /// Cached view-mode shortcuts. Frontend pushes updates via `update_menu_accelerator`.
    /// Defaults are the left pane's accelerators in `cmdr_menu::bar` on this platform
    /// (`menu_bar::spec_accelerator`): Cmd+1 / Cmd+2 on macOS, Ctrl+F2 / Ctrl+F1 on Windows (TC's), Ctrl+1 / Ctrl+2 on Linux.
    pub view_mode_full_accel: Mutex<Option<String>>,
    pub view_mode_brief_accel: Mutex<Option<String>>,
    /// Pin/unpin tab menu item (label toggles based on active tab state)
    pub pin_tab: Mutex<Option<MenuItem<R>>>,
    /// Whether the focused pane's closed-tab stack has entries, deciding "Reopen closed tab". Pushed by
    /// `set_reopen_closed_tab_enabled`, and stored for the same reason as `commands_unavailable_here`: every
    /// item's enabled state is recomputed from all its inputs at once. Starts `false`, matching the item as
    /// it's built.
    pub reopen_closed_tab_enabled: AtomicBool,
    /// The newest trash this session waits to undo, deciding Edit > "Undo move to trash" (enabled
    /// while there is one) and naming it in the label. Pushed by `update_undo_trash_menu`, and
    /// stored for the same reason as `reopen_closed_tab_enabled`. Starts `None`, matching the item
    /// as it's built.
    pub undo_trash_target: Mutex<Option<TrashUndoTarget>>,
    /// What "Select all of the same kind" would select, as `update_select_same_kind_menu` last
    /// pushed it: the item's label, kept so the page bar (`page_bar.rs`) draws the same words.
    pub same_kind_target: Mutex<Option<SameKindTarget>>,
    /// Whether the active tab is pinned, as `update_pin_tab_menu` last pushed it (Pin tab or Unpin
    /// tab), kept for the page bar like `same_kind_target`.
    pub pin_tab_pinned: AtomicBool,
    /// "Show hidden files"' check, kept beside the `CheckMenuItem` so the page bar can draw it
    /// without asking muda (which waits on the main thread). Every writer of the item's check
    /// writes this too: `toggle_hidden_files`, `sync_menu_show_hidden`, and a click.
    pub show_hidden_checked: AtomicBool,
    /// View > Show menu bar's check (Windows and Linux, which a page draws), as `sync_menu_show_menu_bar`
    /// last pushed the `appearance.menuBar` setting. No native item: only a page bar draws it.
    pub show_menu_bar_checked: AtomicBool,
    /// View > Automatic column widths' check: whether the focused pane's tab is in auto, as
    /// `update_auto_column_widths_menu` last pushed it. The page bar reads it; the native item
    /// (a tracked row in `items`) is set from it by `sync_auto_column_widths_check`.
    pub auto_column_widths_checked: AtomicBool,
    /// View > Columns' checks: the focused pane's tab's visible Full-view columns, a
    /// `FullColumnSet`'s bits, as `update_visible_columns_menu` last pushed them. The page bar reads
    /// it; the native items (tracked rows in `items`) are set from it by `sync_visible_columns_checks`.
    pub visible_columns: AtomicU8,
    /// Every shortcut `update_menu_accelerator` pushed onto a bar row, by menu id, as pushed (the
    /// frontend's spelling, `""` for unbound): what the page bar reads its rebinds from, through
    /// the same `rebound_row_key` door the native rebind takes.
    pub pushed_shortcuts: Mutex<HashMap<String, String>>,
    /// The page bar's feed: the last answer sent and its revision (`page_bar.rs`).
    pub page_bar: Mutex<page_bar::BarFeed>,
    /// The right-click menu a page drew last, which a pick from it must name (`page_context.rs`).
    pub page_context: Mutex<page_context::OpenPageMenu>,
    /// The frontend commands the main window's dialog gate refuses right now: every `BLOCKED_BY_DIALOGS`
    /// command while a dialog, an explorer overlay, or the command palette is up, and nothing once it's gone.
    /// Pushed by `set_commands_refused_over_dialog`, whose only writer is
    /// `routes/(main)/menu-dialog-gate.svelte.ts`. Greys those items out, and reverts a refused click on
    /// the two check items (`refuses_over_dialog`).
    pub commands_refused_over_dialog: Mutex<HashSet<String>>,
    /// Generic menu items keyed by menu item ID, for accelerator and enable/disable updates.
    pub items: Mutex<HashMap<String, MenuItemEntry<R>>>,
    /// The `Tracking::Untracked` command items (macOS's app-menu rows, the Zoom presets), kept for
    /// `apply_menu_item_states` alone: tracking decides whether a rebind reaches a row, never
    /// whether it greys.
    pub untracked_items: Mutex<Vec<(&'static str, MenuItem<R>)>>,
    /// What each rebound item's DISPLAY-only accelerator should say now, overriding the one
    /// `MENU_BAR` was built with. `Some` draws that combo, `None` draws nothing at all.
    ///
    /// Written by `update_menu_accelerator` alone, which knows which way a rebind went:
    /// a combo carrying ⌘ / ⌃ / ⌥ becomes a real accelerator and this says `None` so the two
    /// can't both show; anything else can't be registered (`accelerators.rs`'s modifier floor)
    /// and lands here instead. Empty until the first rebind, which is why a fresh bar reads
    /// straight off the spec. A language rebuild throws the map away with the bar it described
    /// and the frontend re-pushes, exactly as it does for real accelerators.
    pub display_accelerators: Mutex<HashMap<String, Option<String>>>,
    /// Sort by submenu (disabled when not in explorer context)
    pub sort_submenu: Mutex<Option<Submenu<R>>>,
    /// The sort the focused pane ASKED for, which View > Sort by checks: never a fallback's
    /// effective column. `None` is a search pane in its ranked order, and the state before the
    /// frontend's first push. Its only writer is `update_sort_menu`; `sort_checks.rs` applies it.
    pub requested_sort: Mutex<Option<RequestedSort>>,
    /// Whether the focused pane's folder has a sort of its own, pushed with `requested_sort`.
    pub folder_sort_pinned: AtomicBool,
    /// Context for the most recent breadcrumb / volume / favorite row context menu.
    /// Holds the target id + name for the picked action (eject, favorite rename / remove).
    /// Cleared (volume_id empty) when a breadcrumb menu was built without an ejectable target.
    pub volume_row_context: Mutex<VolumeRowMenuContext>,
    /// The main app menu, cloned at startup before `app.set_menu()`. `app.set_menu()` swaps the
    /// app-level menu bar back to this when the main / Settings / Debug window gains focus. The
    /// clone shares the same underlying items (Tauri's `Menu` is a reference-counted handle), so
    /// the stored item refs in the fields above keep mutating the live menu.
    #[cfg(target_os = "macos")]
    pub main_menu: Mutex<Option<Menu<R>>>,
    /// The shared viewer menu, built once at startup. Installed via `app.set_menu()` on viewer
    /// focus-gain.
    #[cfg(target_os = "macos")]
    pub viewer_menu: Mutex<Option<Menu<R>>>,
    /// Which app-level menu is installed right now. Lets `activate_window_menu` skip redundant
    /// swaps.
    #[cfg(target_os = "macos")]
    pub active_menu_kind: Mutex<ActiveMenuKind>,
    /// The viewer menu's `Word wrap` CheckMenuItem, captured at build time so `viewer_set_word_wrap`
    /// updates it in O(1) without a tree walk.
    #[cfg(target_os = "macos")]
    pub viewer_word_wrap: Mutex<Option<CheckMenuItem<R>>>,
    /// The viewer menu's Edit > Cut and Edit > Paste, captured at build time for the same reason.
    /// Their enabled state follows `viewer_search_focus`, through `apply_menu_item_states`.
    #[cfg(target_os = "macos")]
    pub viewer_edit_cut: Mutex<Option<MenuItem<R>>>,
    #[cfg(target_os = "macos")]
    pub viewer_edit_paste: Mutex<Option<MenuItem<R>>>,
    /// The label of the viewer whose SEARCH BOX holds keyboard focus, or `None` when none does.
    /// It's the only editable field in a viewer window, so it's what decides whether the two items
    /// above are live. Pushed by each viewer (`viewer_set_search_input_focused`) on the input's
    /// focus and blur, on the search bar closing, and on the window's focus-gain, which is what
    /// makes a window switch converge (`note_viewer_search_focus`).
    ///
    /// ⚠️ Greying is CHROME here as everywhere else, and ⌘X / ⌘V reach the search box whatever
    /// this says: see `viewer_text_edit_enabled`.
    #[cfg(target_os = "macos")]
    pub viewer_search_focus: Mutex<Option<String>>,
    /// The viewer bar's Go items, captured at build time. Their enabled state follows
    /// `viewer_go_enabled`, through `apply_menu_item_states`.
    #[cfg(target_os = "macos")]
    pub viewer_go: Mutex<Option<menu_structure::ViewerGoItems<R>>>,
    /// Which of them lead somewhere in the viewer in front. Pushed by each viewer
    /// (`viewer_set_history_state`, `viewer_set_step_state`) when its answer changes while it has
    /// focus, and again on its focus-gain, so the last push is the front viewer's. Chrome only: a
    /// step with nothing that way is a no-op in the viewer anyway.
    #[cfg(target_os = "macos")]
    pub viewer_go_enabled: Mutex<ViewerGoEnabled>,
}

/// Where the viewer in front can go: the verdicts of its Go menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ViewerGoEnabled {
    /// Through the documents its Markdown links led to.
    pub back: bool,
    pub forward: bool,
    /// Through the files of its folder.
    pub previous_file: bool,
    pub next_file: bool,
}

impl<R: Runtime> Default for MenuState<R> {
    fn default() -> Self {
        Self {
            command_label_refresh: OnceLock::new(),
            show_hidden_files: Mutex::new(None),
            view_mode_full_left: Mutex::new(None),
            view_mode_brief_left: Mutex::new(None),
            view_mode_full_right: Mutex::new(None),
            view_mode_brief_right: Mutex::new(None),
            context: Mutex::new(MenuContext::default()),
            has_existing_license: AtomicBool::new(false),
            explorer_menu_active: AtomicBool::new(true),
            file_operations_blocked: AtomicBool::new(false),
            commands_unavailable_here: Mutex::new(HashSet::new()),
            view_left_pane_submenu: Mutex::new(None),
            view_right_pane_submenu: Mutex::new(None),
            view_mode_active_pane: Mutex::new("left".to_string()),
            view_mode_left: Mutex::new(ViewMode::Brief),
            view_mode_right: Mutex::new(ViewMode::Brief),
            view_mode_full_accel: Mutex::new(
                menu_bar::spec_accelerator(VIEW_MODE_FULL_LEFT_ID, Platform::current()).map(String::from),
            ),
            view_mode_brief_accel: Mutex::new(
                menu_bar::spec_accelerator(VIEW_MODE_BRIEF_LEFT_ID, Platform::current()).map(String::from),
            ),
            pin_tab: Mutex::new(None),
            reopen_closed_tab_enabled: AtomicBool::new(false),
            undo_trash_target: Mutex::new(None),
            same_kind_target: Mutex::new(None),
            pin_tab_pinned: AtomicBool::new(false),
            show_hidden_checked: AtomicBool::new(false),
            show_menu_bar_checked: AtomicBool::new(true),
            auto_column_widths_checked: AtomicBool::new(true),
            visible_columns: AtomicU8::new(FullColumnSet::DEFAULT.bits()),
            pushed_shortcuts: Mutex::new(HashMap::new()),
            page_bar: Mutex::new(page_bar::BarFeed::default()),
            page_context: Mutex::new(page_context::OpenPageMenu::default()),
            commands_refused_over_dialog: Mutex::new(HashSet::new()),
            items: Mutex::new(HashMap::new()),
            untracked_items: Mutex::new(Vec::new()),
            display_accelerators: Mutex::new(HashMap::new()),
            sort_submenu: Mutex::new(None),
            requested_sort: Mutex::new(None),
            folder_sort_pinned: AtomicBool::new(false),
            volume_row_context: Mutex::new(VolumeRowMenuContext::default()),
            #[cfg(target_os = "macos")]
            main_menu: Mutex::new(None),
            #[cfg(target_os = "macos")]
            viewer_menu: Mutex::new(None),
            #[cfg(target_os = "macos")]
            active_menu_kind: Mutex::new(ActiveMenuKind::default()),
            #[cfg(target_os = "macos")]
            viewer_word_wrap: Mutex::new(None),
            #[cfg(target_os = "macos")]
            viewer_edit_cut: Mutex::new(None),
            #[cfg(target_os = "macos")]
            viewer_edit_paste: Mutex::new(None),
            #[cfg(target_os = "macos")]
            viewer_search_focus: Mutex::new(None),
            #[cfg(target_os = "macos")]
            viewer_go: Mutex::new(None),
            #[cfg(target_os = "macos")]
            viewer_go_enabled: Mutex::new(ViewerGoEnabled::default()),
        }
    }
}

impl<R: Runtime> MenuState<R> {
    /// Whether the main window's dialog gate refuses `command_id` right now (`commands_refused_over_dialog`).
    pub fn refuses_over_dialog(&self, command_id: &str) -> bool {
        self.commands_refused_over_dialog
            .lock_ignore_poison()
            .contains(command_id)
    }

    /// Give a tracked menu-bar item a new label, keeping whatever display-only shortcut it draws.
    ///
    /// For an item whose words depend on live state ("Select all of the same kind", which names
    /// what the cursor row would select, and "Undo move to trash", which names what it would put
    /// back). Two things have to move together, which is
    /// why this isn't a bare `set_text`:
    ///
    /// - on Linux the display-only shortcut lives INSIDE the label, so it's recomposed here;
    /// - [`MenuItemEntry::label`] is what `update_menu_item_accelerator` rebuilds the item from, so
    ///   leaving it stale would revert the label the next time the user rebinds the command.
    ///
    /// ❗ On macOS the caller must follow with `set_display_accelerators`: `set_text` replaces the
    /// `NSMenuItem`'s attributed title with a plain one, and the dimmed glyph goes with it.
    pub fn set_item_label(&self, menu_id: &str, label: String) -> Result<(), String> {
        if !self.has_native_bar() {
            return Ok(());
        }
        let shortcut = match self.display_accelerators.lock_ignore_poison().get(menu_id) {
            Some(rebound) => rebound.clone(),
            None => menu_bar::spec_display_accelerator(menu_id, Platform::current()).map(str::to_string),
        };
        let built = match shortcut {
            Some(shortcut) => display_accelerator_label(&label, &shortcut, Platform::current()),
            None => label.clone(),
        };
        // ❗ `set_text` waits on the main thread, and this runs off it too (the `cmdr` command's
        // label refresh), so no lock may be held across it: a main-thread command taking `items`
        // meanwhile would deadlock the app. The label is stored first, so a rebind that swaps the
        // item in the gap rebuilds it from the new words.
        let item = {
            let mut items = self.items.lock_ignore_poison();
            let entry = items
                .get_mut(menu_id)
                .ok_or_else(|| format!("The menu bar holds no `{menu_id}` item"))?;
            entry.label = label;
            entry.item.clone()
        };
        item.set_text(built).map_err(|e| e.to_string())
    }

    /// Store every item reference a freshly built bar hands back, and return the bar itself.
    ///
    /// Both paths that build a bar end in the same assignments: the startup build
    /// (`install::at_startup`) and a language rebuild (`rebuild::rebuild_menu_bar`).
    /// Handing the `Menu` back only from here means a new [`MenuItems`] field can't be
    /// stored in one path and quietly forgotten in the other.
    pub fn store_item_refs(&self, items: MenuItems<R>) -> Menu<R> {
        *self.show_hidden_files.lock_ignore_poison() = Some(items.show_hidden_files);
        *self.view_mode_full_left.lock_ignore_poison() = Some(items.view_mode_full_left);
        *self.view_mode_brief_left.lock_ignore_poison() = Some(items.view_mode_brief_left);
        *self.view_mode_full_right.lock_ignore_poison() = Some(items.view_mode_full_right);
        *self.view_mode_brief_right.lock_ignore_poison() = Some(items.view_mode_brief_right);
        *self.view_left_pane_submenu.lock_ignore_poison() = Some(items.view_left_pane_submenu);
        *self.view_right_pane_submenu.lock_ignore_poison() = Some(items.view_right_pane_submenu);
        *self.pin_tab.lock_ignore_poison() = Some(items.pin_tab);
        *self.items.lock_ignore_poison() = items.items;
        *self.untracked_items.lock_ignore_poison() = items.untracked_items;
        // The overrides described the bar being replaced, so they go with it. The frontend
        // re-pushes every custom shortcut after a rebuild (`MenuBarRebuilt`), which is what
        // puts back the real accelerators too.
        self.display_accelerators.lock_ignore_poison().clear();
        *self.sort_submenu.lock_ignore_poison() = Some(items.sort_submenu);
        items.menu
    }
}

/// Whether this desktop's menus live in a native bar (`MenuModel::SystemMenuBar`: macOS). Everywhere
/// else the page draws the bar (`page_bar.rs`), so no native bar is built and every push only stores
/// its fact for the page. Asked of the convention, ❌ never the platform, as the frontend does.
pub fn builds_native_bar() -> bool {
    crate::platform::conventions().menu_model == crate::platform::MenuModel::SystemMenuBar
}

impl<R: Runtime> MenuState<R> {
    /// Whether a native bar was built and its handles stored (`store_item_refs` stores them all at
    /// once, so one stands for every one). False where the page draws the bar ([`builds_native_bar`]):
    /// the pushes that write native items then stop after storing their fact.
    pub fn has_native_bar(&self) -> bool {
        self.show_hidden_files.lock_ignore_poison().is_some()
    }

    /// Runs the [`CommandLabelRefresh`] the startup build was handed.
    fn refresh_command_label(&self, app: &AppHandle<R>) {
        if let Some(refresh) = self.command_label_refresh.get() {
            refresh(app);
        }
    }
}

/// A clone of the menu handle stored in `slot`, with the lock already released.
///
/// ❗ Take a handle out this way before calling anything on it. Every menu call (`set_enabled`,
/// `set_checked`, `is_checked`, `set_text`, …) waits on the main thread, so holding a `MenuState`
/// lock across one from any other thread deadlocks against a main-thread command taking the same
/// lock. Handles are cheap reference-counted clones of the live item.
pub(crate) fn cloned_handle<T: Clone>(slot: &Mutex<Option<T>>) -> Option<T> {
    slot.lock_ignore_poison().clone()
}

/// Result struct for menu items that need to be stored.
pub struct MenuItems<R: Runtime> {
    pub menu: Menu<R>,
    pub show_hidden_files: CheckMenuItem<R>,
    /// Per-pane view-mode CheckMenuItems (only the left pair carries the
    /// accelerator at construction time; the right pair gets it after the
    /// frontend's first `update_view_mode_menu` call if right is the saved
    /// active pane).
    pub view_mode_full_left: CheckMenuItem<R>,
    pub view_mode_brief_left: CheckMenuItem<R>,
    pub view_mode_full_right: CheckMenuItem<R>,
    pub view_mode_brief_right: CheckMenuItem<R>,
    /// Per-pane submenus (Full at position 0, Brief at position 1), used by
    /// `rebuild_view_mode_items` to reinsert items after accelerator changes.
    pub view_left_pane_submenu: Submenu<R>,
    pub view_right_pane_submenu: Submenu<R>,
    /// Pin/unpin tab menu item (label updated dynamically by frontend)
    pub pin_tab: MenuItem<R>,
    /// Generic menu items for accelerator updates, keyed by menu item ID.
    pub items: HashMap<String, MenuItemEntry<R>>,
    /// The `Tracking::Untracked` command items, by menu id: no rebind reaches them, but their
    /// enabled state follows the same fold as everyone's.
    pub untracked_items: Vec<(&'static str, MenuItem<R>)>,
    /// Sort by submenu (disabled when not in explorer context)
    pub sort_submenu: Submenu<R>,
}

/// Sets View > Automatic column widths' native check from `MenuState.auto_column_widths_checked`.
/// Found by id among the tracked items at call time, so a rebind's replacement is the one reached.
/// Also what undoes muda's own toggle on a click: the check moves when the frontend's push lands.
pub(crate) fn sync_auto_column_widths_check<R: Runtime>(menu_state: &MenuState<R>) {
    let checked = menu_state
        .auto_column_widths_checked
        .load(std::sync::atomic::Ordering::Relaxed);
    // A handle, so no lock is held across `set_checked`, which waits on the main thread.
    let item = menu_state
        .items
        .lock_ignore_poison()
        .get(AUTO_COLUMN_WIDTHS_ID)
        .map(|entry| entry.item.clone());
    let Some(TrackedItem::Check(item)) = item else {
        return;
    };
    if let Err(e) = item.set_checked(checked) {
        log::warn!(target: "menu", "Couldn't set the Automatic column widths check: {e}");
    }
}

/// The focused tab's visible columns as `update_visible_columns_menu` last pushed them.
pub(crate) fn visible_columns<R: Runtime>(menu_state: &MenuState<R>) -> FullColumnSet {
    FullColumnSet::from_bits(menu_state.visible_columns.load(std::sync::atomic::Ordering::Relaxed))
}

/// Sets View > Columns' native checks from `MenuState.visible_columns`, the same way
/// [`sync_auto_column_widths_check`] sets its one: found by id at call time, and what undoes muda's
/// own toggle on a click.
pub(crate) fn sync_visible_columns_checks<R: Runtime>(menu_state: &MenuState<R>) {
    let visible = visible_columns(menu_state);
    for column in FullColumn::ALL {
        // A handle, so no lock is held across `set_checked`, which waits on the main thread.
        let item = menu_state
            .items
            .lock_ignore_poison()
            .get(column.menu_id())
            .map(|entry| entry.item.clone());
        let Some(TrackedItem::Check(item)) = item else {
            continue;
        };
        if let Err(e) = item.set_checked(visible.contains(column)) {
            log::warn!(target: "menu", "Couldn't set the {} column's check: {e}", column.word());
        }
    }
}
