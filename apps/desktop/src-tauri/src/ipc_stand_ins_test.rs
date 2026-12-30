//! Stand-ins for the commands this OS doesn't have, so the `bindings.ts` export writes the same
//! file on every OS. A `stand_ins:` list in `ipc_command_manifest!` names them, and only the
//! type collector reads it.
//!
//! Each one repeats its command's doc comment and signature, which is all `bindings.ts` holds of
//! it: change the two together. When they differ, `bindings-fresh` goes red on the OS whose half
//! the committed file doesn't match.
//!
//! ❌ Never a `#[tauri::command]`: without it, dispatch can't take a stand-in. And test builds
//! only, off the command's own OS.
#![cfg(test)]
#![expect(unused_variables, reason = "a stand-in has its command's parameters and no body")]
#![expect(dead_code, reason = "nothing builds the values the stand-ins' types describe")]

use tauri::AppHandle;

use cli::{CliCommandResult, CliCommandStatus};
use dock::{DockPinFailure, DockPinState};
use memory::MemoryDiagnostics;
use reveal::{FinderExtensionStatus, RevealHandlerStatus};
use services_menu::ServicesSelection;
#[cfg(target_os = "linux")]
use {
    crate::file_system::terminal::{OpenTerminalError, OpenTerminalOutcome, TerminalAppList},
    crate::file_system::text_editor::TextEditorList,
    cmdr_fs::deadline::TimedOut,
    retry::RetryOpenWithError,
};

// The payload types of modules only the command's own OS compiles.
#[path = "cli/wire.rs"]
mod cli;
#[path = "dock/wire.rs"]
mod dock;
#[path = "system_memory/platform/diagnostics/wire.rs"]
mod memory;
#[cfg(target_os = "linux")]
#[path = "menu/open_with/retry/wire.rs"]
mod retry;
#[path = "reveal/registration/wire.rs"]
mod reveal;
#[path = "services_menu/wire.rs"]
mod services_menu;

// ── macOS only ────────────────────────────────────────────────────────

/// The name of the app a file opens in by default, for the "Opening in …" toast that
/// Enter and double-click raise, and the missing-app toast's "Open in …" button.
///
/// Unless `ignore_rules`, an open rule with an Open app for the extension answers first: its name,
/// or `None` when that app is gone (the open then refuses with `ruleAppMissing`, whose toast
/// replaces this one). With `ignore_rules`, or with no rule, the OS's default answers, asked by
/// the file's extension only
/// (`macos_icons::default_app_path_for_extension`), so a file on a slow share answers as fast
/// as a local one. `None` when the file has no extension, nothing claims it, or the lookup
/// overran: the toast then words its nameless variant.
#[specta::specta]
pub async fn default_app_name(path: String, ignore_rules: bool) -> Option<String> {
    unreachable!()
}

/// Pushes what `Cmdr > Services` should act on: the focused pane's selection, or
/// its cursor row when nothing is selected.
///
/// Sync on purpose. It's a value store swap, no I/O and no AppKit, and it runs on
/// every selection change, so an `async` hop would cost more than the work.
///
/// Separate from `update_menu_context` because the two answer different questions
/// at different moments. That one is the RIGHT-CLICKED row and every context menu
/// overwrites it; this one is what is selected RIGHT NOW, which is what AppKit asks
/// for whenever the user opens the Services submenu.
#[specta::specta]
pub fn update_services_selection(selection: ServicesSelection) {
    unreachable!()
}

/// Whether we may offer to put Cmdr in the Dock, and whether it's already there.
///
/// A slow or unreachable `cfprefsd` answers `PreferencesUnreadable`, which keeps the nudge silent
/// rather than firing on a guess.
#[specta::specta]
pub async fn get_dock_pin_state() -> DockPinState {
    unreachable!()
}

/// Adds Cmdr to the Dock as the first tile and restarts the Dock so it appears.
///
/// Only ever called after the person says yes to the nudge. It re-checks everything
/// [`get_dock_pin_state`] checked, so a stale answer can't turn into a write we'd never have
/// offered.
#[specta::specta]
pub async fn add_cmdr_to_dock() -> Result<(), DockPinFailure> {
    unreachable!()
}

/// Snapshot this process's memory: the footprint, the allocators' own accounting,
/// SQLite's page-cache slab, and the kernel's VM map folded by tag with a per-tag
/// region-size histogram.
///
/// `sizesPerTag` caps the histogram (0 asks for tag totals only); it's clamped to
/// 24. Runs off the IPC thread because the walk costs one syscall per
/// map entry — single-digit milliseconds for a few thousand regions, but not free.
///
/// Reading the result: `system_memory/platform/diagnostics.rs`. macOS only; the Mach queries
/// behind it don't exist elsewhere.
#[specta::specta]
pub async fn get_memory_diagnostics(sizes_per_tag: u32) -> MemoryDiagnostics {
    unreachable!()
}

/// Whether reveals from other apps currently land in Cmdr, who holds the key if not, and
/// whether this copy may take it.
#[specta::specta]
pub async fn get_reveal_handler_state() -> RevealHandlerStatus {
    unreachable!()
}

/// Take the `NSFileViewer` key, or give it up. Returns the state the OS is left in, so
/// the Settings row renders the truth rather than what it asked for.
#[specta::specta]
pub async fn set_reveal_handler_enabled(enabled: bool) -> RevealHandlerStatus {
    unreachable!()
}

/// Whether the Finder extension is on, read through to macOS, and whether this copy may switch it.
#[specta::specta]
pub async fn get_finder_extension_status() -> Option<FinderExtensionStatus> {
    unreachable!()
}

/// Switch the Finder extension. Returns the state macOS is left in, so the row renders the truth.
#[specta::specta]
pub async fn set_finder_extension_enabled(enabled: bool) -> Option<FinderExtensionStatus> {
    unreachable!()
}

/// Where the `cmdr` command stands. `None` only if the filesystem didn't answer in time.
#[specta::specta]
pub async fn get_cli_command_status() -> Option<CliCommandStatus> {
    unreachable!()
}

/// Put the `cmdr` command on PATH. `admin_prompt` is the sentence macOS shows in its password
/// dialog, when the folder needs one; the frontend words it so it's in the user's language.
#[specta::specta]
pub async fn install_cli_command(app: AppHandle, admin_prompt: String) -> CliCommandResult {
    unreachable!()
}

/// Take the `cmdr` command off PATH, if it's ours to take.
#[specta::specta]
pub async fn uninstall_cli_command(app: AppHandle, admin_prompt: String) -> CliCommandResult {
    unreachable!()
}

// ── macOS and Windows ─────────────────────────────────────────────────

/// The terminal apps installed on this machine, plus which one `app_choice` names.
///
/// `app_choice` is the stored `behavior.openTerminalHereApp` value, passed in
/// rather than read here: the frontend owns the settings store, and Rust's own
/// loader is the startup-time read only (`settings/CLAUDE.md`).
///
/// The settings row calls this on every render. Each app costs one installed-app
/// lookup plus an icon read, so there's nothing to cache; the timeout only bounds an
/// icon read on a stalled mount.
#[cfg(target_os = "linux")]
#[specta::specta]
pub async fn list_terminal_apps(app_choice: String) -> TimedOut<TerminalAppList> {
    unreachable!()
}

/// Opens `path` in the terminal app `app_choice` names.
///
/// `path` is the folder the pane resolved (the cursor's folder, or the pane's own),
/// and `volume_id` is the volume it came from: the refusal for MTP, ADB, and other
/// path-less locations keys on the volume's capabilities, never on the path string.
///
/// Answers with an outcome rather than a bare success, so the frontend can word the
/// uninstalled-app fallback and the path-less refusal without parsing anything.
#[cfg(target_os = "linux")]
#[specta::specta]
pub async fn open_terminal_here(
    path: String,
    volume_id: String,
    app_choice: String,
) -> Result<OpenTerminalOutcome, OpenTerminalError> {
    unreachable!()
}

/// What to call the app `app_choice` names, for the toast that says it's gone.
///
/// `null` when Cmdr carries no name for it, so the caller words the nameless
/// variant instead of showing a bundle id. Sync and I/O-free: it's a table lookup,
/// which is the only thing left once the app itself has been uninstalled.
#[cfg(target_os = "linux")]
#[specta::specta]
pub fn terminal_app_display_name(app_choice: String) -> Option<String> {
    unreachable!()
}

/// Runs again an "Open with" launch a password held back, once the main window's prompt has
/// the password. `retry_id` names the launch its refusal parked (`OpenWithUnlock::retry_id`);
/// the app and the rows stay in Rust, so no window can name an app or a file of its own. The
/// copy runs off the main thread, and it answers through the same events a menu click does.
#[cfg(target_os = "linux")]
#[specta::specta]
pub async fn retry_open_with(app: AppHandle, retry_id: String) -> Result<(), RetryOpenWithError> {
    unreachable!()
}

/// The text editors on this Mac, the system default, and which one `app_choice`
/// names.
///
/// The settings row calls this on mount and after every write of its setting, and a
/// "Choose an app…" pick calls it with the picked path to learn what to store
/// (`chosenId`). One LaunchServices query plus a name and an icon read per app, so
/// nothing caches it; the timeout only bounds a read on a stalled mount.
#[cfg(target_os = "linux")]
#[specta::specta]
pub async fn list_text_editors(app_choice: String) -> TimedOut<TextEditorList> {
    unreachable!()
}

/// Deliver any reveal that arrived before this window could act on it.
///
/// Called once per main-window lifetime, after the `mcp-*` listeners are up. It also
/// arms the direct path: from here on a reveal is delivered as it arrives instead of
/// being parked. On Windows it also runs a parked jump-list task (`crate::shell_open`).
///
/// Returns immediately; the pane move runs on the async runtime, because the frontend
/// that has to answer it is the same frontend that would be waiting on this call.
#[cfg(target_os = "linux")]
#[specta::specta]
pub async fn drain_pending_reveals(app: AppHandle) {
    unreachable!()
}
