//! Window-management event payloads.
//!
//! These events target a specific window via `Event::emit_to(handle, target)`
//! rather than broadcasting via `Event::emit`: the native menu pushes per-window actions,
//! and the viewer's restricted settings round-trip back through the main window.
//!
//! The structs live here (always compiled) because `collect_events!` in `ipc.rs`
//! can't `#[cfg]`-gate inline and the emit sites are spread across `mcp/`,
//! `menu/`, and `commands/`. Each emit site just builds the struct and calls
//! `.emit_to(app, target)`. Same always-compiled-module pattern the MTP,
//! network, and system-events modules use.
//!
//! Wire-name discipline: every struct's kebab-cased name must equal the existing
//! string event name, or it pins the name via `#[tauri_specta(event_name = "…")]`.
//! Switching from a raw string emit to a typed `Event` must not change the wire
//! name (the listening windows already have the matching capability permission;
//! see `capabilities/{default,settings,viewer}.json`).

use serde::{Deserialize, Serialize};
use tauri_specta::Event;

/// `execute-command`: the single unified menu/cross-window command relay. The
/// native menu (`menu/menu_handlers.rs`), the Dock menu, the MCP dialog/app tools
/// (`crates/cmdr-tools/src/actions/`), and the settings window's License section all emit this to
/// the main window, which narrows `command_id` to a registry `CommandId` and
/// dispatches it down the road `road` names. Wire key stays `commandId` via `rename_all`.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct ExecuteCommand {
    pub command_id: String,
    /// The road it came in by, which the main window dispatches it down.
    pub road: CommandRoad,
}

impl ExecuteCommand {
    /// `command_id`, down `road`.
    pub fn new(command_id: impl Into<String>, road: CommandRoad) -> Self {
        Self {
            command_id: command_id.into(),
            road,
        }
    }
}

/// Which road an `execute-command` came in by. The main window maps it onto its own
/// `DispatchSource` (`listener-setup.ts`'s `dispatcherForRoad`), which its gates read and its
/// usage tally reports as the command's trigger (`analytics/DETAILS.md` § `command_used`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum CommandRoad {
    /// The menu bar: a native click or its accelerator (the menu event can't say which), or a key
    /// that picked a page-drawn bar's row (`page_bar.rs`). The main window's `menu` road.
    MenuBar,
    /// The Dock menu (macOS) or the taskbar's jump list (Windows): a click with Cmdr in the
    /// background.
    Dock,
    /// An MCP tool: an outside client or Ask Cmdr, which the event can't tell apart.
    Mcp,
    /// Another Cmdr window asking the main one (the settings window's License section).
    OtherWindow,
    /// A right-click menu's command row (its id carries `cmdr_menu::ids::CONTEXT_ROW_PREFIX`).
    ContextMenu,
    /// A pointer click on a row of a bar the page draws (or of its main-menu button). Never a key:
    /// not a chord and not the open menu's own keys, so this alone lets a file-moving row run with
    /// a text field focused (`routes/(main)/text-field-gate.ts`).
    BarClick,
    /// A key picked a row of a bar the page draws (or of its main-menu button) that took the
    /// keyboard from a text field. The main window refuses a file-moving command from it whatever
    /// holds focus by the time it lands: the pick was aimed at the field, and focus moving on in
    /// the meantime can't hand the command to the file list (#1464).
    BarKeyInTextField,
}

/// `queue-select-all`: Edit > Select all (⌘A) while the operation queue window
/// is focused. The menu accelerator fires before the webview sees the key, and
/// the native `selectAll:` every other secondary window gets would select the
/// page's TEXT; the queue's ⌘A means "check every row for Cancel selected",
/// which only its page can do. Payloadless, emitted to `queue` only.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
pub struct QueueSelectAll;

/// `show-search-result-in-folder`: a snapshot context-menu click. The primary
/// right-clicked path travels with the event so the frontend never rereads a
/// potentially different cursor or selection after the native popup closes.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct ShowSearchResultInFolder {
    pub path: String,
}

/// `viewer-word-wrap-toggled`: the View > Word wrap menu item was clicked while a
/// viewer window had focus. Emitted to that specific viewer's label.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
pub struct ViewerWordWrapToggled;

// Which viewer Edit action was picked; the context menus' vocabulary (`cmdr_menu::context`).
pub use cmdr_menu::context::click::ViewerEditActionKind;

/// `viewer-edit-action`: Edit > Copy or Edit > Select all was picked while a viewer window
/// had focus. Emitted to that viewer's label.
///
/// ⚠️ These two are Custom items rather than the Predefined ones their Cut / Paste neighbours
/// still are, because AppKit's `copy:` / `selectAll:` selectors reach the DOM and the viewer's
/// text isn't there: `.file-content` is `user-select: none` (the viewer owns an offset-based
/// selection model of its own), so the only selectable text left in the window is the status
/// bar, and a native Select all would highlight the footer. Cut and Paste stay Predefined so
/// ⌘X / ⌘V keep working in the viewer's search box.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct ViewerEditAction {
    pub action: ViewerEditActionKind,
}

/// `viewer-context-menu-action`: Copy or Select all was picked from the viewer's right-click menu
/// over the file text. Emitted to that viewer's label.
///
/// Its own event rather than a `ViewerEditAction`: the bar's pair hands both actions to the
/// search box while it has focus, and a right-click on the text leaves focus where it was, so
/// this pair always acts on the file.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct ViewerContextMenuAction {
    pub action: ViewerEditActionKind,
}

/// Which way a viewer's document history steps. A typed variant rather than a string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ViewerHistoryDirection {
    /// Go > Back: the document shown before the last followed link.
    Back,
    /// Go > Forward: undoes a Back.
    Forward,
}

/// `viewer-history-action`: Go > Back or Go > Forward was picked while a viewer window had
/// focus. Emitted to that viewer's label, which owns its own history (the documents its
/// Markdown links led to) and runs the same step its keys do.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct ViewerHistoryAction {
    pub direction: ViewerHistoryDirection,
}

/// `viewer-step-action`: Go > Previous file or Go > Next file was picked while a viewer window
/// had focus. Emitted to that viewer's label, which runs the same step its keys do.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct ViewerStepAction {
    pub direction: crate::file_viewer::ViewerStepDirection,
}

// One thing a queue row's menu can do: `cmdr_menu::context::popups`, beside the menu it labels.
pub use cmdr_menu::context::popups::QueueRowMenuAction;

/// `queue-row-context-action`: an item was picked from a queue row's right-click menu. Emitted
/// to the `queue` window, which runs it on the row it opened the menu over, through the same
/// action that row's key runs.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct QueueRowContextAction {
    pub action: QueueRowMenuAction,
}

/// `function-key-bar-hide-requested`: the function key bar's right-click context
/// menu's "Hide function key bar" item was clicked. No payload: the frontend
/// owns both the setting write and the confirmation toast. Emitted to the main
/// window, the only place the bar renders.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
pub struct FunctionKeyBarHideRequested;

/// `tags-skipped`: a color-tag toggle (keyboard command or context-menu circle) left
/// `count` files alone because their existing tags couldn't be read or fully decoded
/// (`file_system::tags_io::toggle_colors`), and `gone` more because they aren't there any
/// more. Emitted to the main window, which raises a warning toast, so the person learns why
/// those files didn't change color.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct TagsSkipped {
    pub count: u32,
    pub gone: u32,
}

/// `tags-may-have-changed`: the Finder tags of these rows may read differently on disk now: a
/// tag write landed or was refused partway, an undo or a tag rename put others back, or another
/// client of a share changed them (`host_wiring/panes.rs`). Emitted to the main window, whose
/// search results panes hold rows of no listing: they read the ones they show again
/// (`read_tags`). A folder's pane hears its own changes through `directory-diff`.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct TagsMayHaveChanged {
    /// The rows' paths, each once.
    pub paths: Vec<String>,
}

/// `tab-context-action`: a tab right-click context-menu item was clicked. The
/// `action` is the raw menu item id (`TAB_PIN_ID` / `TAB_CLOSE_OTHERS_ID` /
/// `TAB_CLOSE_ID`); the FE maps it. Emitted to the main window.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct TabContextAction {
    pub action: String,
}

/// Which way a mouse gesture walks the pane history. A typed direction rather
/// than a raw button number or swipe delta: the frontend dispatches a command
/// from it, and reading either shape is `mouse_nav.rs`'s job alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum MouseNavDirection {
    Back,
    Forward,
}

/// `mouse-nav`: a back / forward navigation gesture finished over the main
/// window — a mouse's X1/X2 side button, or the swipe a Logi Options+ mouse
/// substitutes for it. macOS only, emitted by the AppKit event monitor in
/// `mouse_nav.rs`; on Linux the frontend reads the buttons straight off the DOM.
/// Emitted to the main window, which dispatches `nav.back` / `nav.forward` on
/// the same bus as `⌘[` / `⌘]`.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct MouseNav {
    pub direction: MouseNavDirection,
}

/// `foreground-operation`: the operation queue asks the main window to show one
/// operation in its progress dialog (the row's Foreground button). Carries only
/// the id: the registry snapshot both windows already receive is the single
/// source of truth for everything else about that operation. Emitted by the
/// queue window's frontend and listened for by the main window; Rust never emits
/// it, exactly like `execute-command` from the settings window.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct ForegroundOperation {
    pub operation_id: String,
}

/// `open-error-report`: a window that doesn't host the error-report dialog (the queue
/// window's failed or stalled row, the settings window's update-failure link) asks the main
/// window to open it, pre-filled. Emitted by the frontend and listened for by the main
/// window; Rust never emits it. The note is the user-visible pre-fill the person can still
/// edit before anything is sent, and `from` feeds the dialog-opened breadcrumb.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct OpenErrorReport {
    pub initial_note: String,
    pub from: crate::error_reporter::breadcrumbs::ErrorReportEntry,
}

/// `reveal-path`: show a folder in the main window's focused pane. Two emitters:
/// the settings window's "Open memory folder" button, which knows only that it
/// wants the folder shown (the path comes from Rust's `ask_cmdr_memory_folder`,
/// because it moves with `CMDR_DATA_DIR`), and the Dock tile menu's tab rows
/// (`dock/menu/`), where the path is the row the user clicked.
///
/// ⚠️ The payload is why this isn't `execute-command`, which carries a bare
/// `command_id` and nothing else.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct RevealPath {
    pub path: String,
}

/// `open-favorite`: open a favorite in the main window's focused pane, exactly as
/// picking it in the favorites menu does. Emitted by the Dock tile menu's bookmark
/// rows (`dock/menu/`).
///
/// ⚠️ By id, never by path: the path of a favorite on an unmounted share resolves
/// onto the boot disk, while the favorite's row names its volume, which then dials.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct OpenFavorite {
    /// The favorite's store id, without the `fav-` prefix its volume row carries.
    pub favorite_id: String,
}

/// `persist-restricted-setting`: the viewer (a restricted-capability window with
/// no store access) forwards an allowlisted setting write to the main window,
/// which persists it through the normal store pipeline. Emitted to the main
/// window from `persist_restricted_window_setting`.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct PersistRestrictedSetting {
    pub id: String,
    pub value: bool,
}

/// `open-with-not-on-this-mac`: an "Open with" click on a file whose volume hands
/// out paths no other app can open right now, so no app was launched. The main
/// window says so in a toast; without it, the app would open on a file that isn't
/// there, or the click would do nothing.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct OpenWithNotOnThisMac {
    /// The chosen app's display name (its bundle name without `.app`, the name Windows lists
    /// it under). `None` for Windows' "Choose another app", which hadn't picked one yet.
    pub app_name: Option<String>,
}

/// `open-with-no-plain-path`, Windows: an "Open with" click on a file whose path has no plain
/// spelling another app reads as this same file (past 259 characters, a name ending in a dot or
/// space, a device name like `CON`), so nothing launched. The toast is Enter's own for the same
/// refusal (`fileExplorer.open.noPlainPath`).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct OpenWithNoPlainPath {
    /// The first row's own name.
    pub file_name: String,
}
