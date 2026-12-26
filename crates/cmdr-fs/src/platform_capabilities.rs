//! What this OS lets Cmdr offer, as one typed answer the frontend reads instead of asking which OS
//! it runs on. The app's `platform/` answers every field per OS, and its `frontend.rs` hands the answer to every webview. See
//! `apps/desktop/src/lib/platform/DETAILS.md` § Capabilities.

/// One flag per OS-provided feature the UI shows or hides. `true` means the backend can do it on
/// this OS, so the surface for it exists; `false` means it hides on purpose, never by accident.
///
/// Named after the UI that asks. A new field is a compile error in every arm until each OS
/// answers it, and in the browser demo's table (`lib/demo/platform.ts`) through the generated
/// TS type.
// DEFAULT-OK: an OS that offers nothing, what a caller reads before anything told it the OS.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PlatformCapabilities {
    /// Quick Look previews of the cursor file (`file.quickLook`).
    pub quick_look: bool,
    /// The OS's own Get Info panel for a file (`file.getInfo`).
    pub get_info: bool,
    /// Asking Finder to trash what a cloud drive refused Cmdr ("Ask Finder to delete" and its
    /// Settings > Advanced switch, cmdr-reports#164).
    pub ask_finder_to_trash: bool,
    /// "Open terminal here": the known-terminals table, the F9 slot, and the Terminal settings card.
    pub open_terminal_here: bool,
    /// Picking the app F4 opens files in (the Text editor settings card and its first-use hint).
    pub text_editor_choice: bool,
    /// Cmdr's own per-extension "open with this app" rules: the Settings page that lists them and
    /// the "Cmdr rule for .ext files" menu (`file_system/open_rules/`).
    pub open_with_rules: bool,
    /// Cloud-file actions on synced folders: keep offline, remove download, and the Google Drive
    /// items.
    pub cloud_file_actions: bool,
    /// The system's color tags on files (`tags.toggle*`).
    pub color_tags: bool,
    /// The OS gives the app an app menu that owns Quit, Hide, Hide others, and Show all, keys
    /// included (`app.hide`, `app.hideOthers`, `app.showAll` exist only here; `app.quit` is the
    /// OS's item here and Cmdr's own command elsewhere).
    pub app_menu: bool,
    /// The app menu's Services submenu, fed with the focused pane's selection.
    pub services_menu: bool,
    /// A Full Disk Access permission the user can grant: the onboarding step, the status badge,
    /// and every "open System Settings" offer.
    pub full_disk_access: bool,
    /// Cmdr's Finder extension (the settings card and its nudge).
    pub finder_extension: bool,
    /// Cmdr can answer other apps' "Show in Finder" (the settings card, its nudge and notice).
    pub reveal_handler: bool,
    /// The offer to keep Cmdr in the Dock.
    pub dock_pin: bool,
    /// Cmdr can switch the keyboard's live F-key mode while it's active (the setting and its
    /// one-time prompt, `fkey_mode/`).
    pub standard_function_keys: bool,
    /// Installing the `cmdr` terminal command (`app.toggleCliCommand`).
    pub cli_command: bool,
    /// The window's title bar is drawn by the page, under the OS's window buttons, so the page
    /// leaves room for them (`--titlebar-height`). Where `false`, the OS draws the title bar
    /// outside the webview.
    pub overlay_title_bar: bool,
    /// Child windows (Settings, the queue, Debug) open see-through over a material the OS draws
    /// behind the webview (`setEffects`). Where `false` they open opaque in the system appearance:
    /// a transparent window there shows whatever sits behind it.
    pub window_material: bool,
    /// An image engine for OCR and tags, so the Image indexing settings exist.
    pub image_indexing: bool,
    /// A Local Network permission the OS asks the user for (the explainer in Network settings).
    pub local_network_permission: bool,
    /// This build ships a local model runtime, so the Local AI option and its settings card exist.
    /// The backend's `is_local_ai_supported` narrows it further on the running machine.
    pub local_ai: bool,
    /// The OS's document framework writes the `.sb-` safe-save files the listing filter knows (the
    /// "Show safe-save files" setting).
    pub safe_save_files: bool,
    /// A folder named `X.app` is an app the OS opens (the archives settings' bundle row).
    pub app_bundles: bool,
    /// Cmdr offers a way into full screen, so the "Esc exits full screen" setting and its hint
    /// exist.
    pub full_screen: bool,
    /// The page draws the window's menu bar, so the user can hide it: View > Show menu bar, the
    /// `appearance.menuBar` setting, and `view.toggleMenuBar` exist (D5, `menu-model.md`).
    pub hideable_menu_bar: bool,
    /// Cmdr ships as a Homebrew cask (the onboarding note asking for a star on the cask).
    pub homebrew_cask: bool,
    /// A system-wide shortcut works from any app (the global "go to latest download" shortcut).
    pub global_shortcuts: bool,
    /// Cmdr can read its own process's memory map (the `memory_diagnostics` tool). No UI asks: it
    /// decides whether that tool exists on this OS.
    pub memory_diagnostics: bool,
    /// Cmdr can read its own threads' names and CPU times (the `cpu_diagnostics` tool). No UI asks:
    /// it decides whether that tool exists on this OS.
    pub cpu_diagnostics: bool,
    /// This build carries the MCP server's HTTP door (debug and E2E builds, `test_mode::E2E_HONORED`), so
    /// its switch and port setting exist. Release builds reach agents through the socket alone.
    pub mcp_http_door: bool,
}
