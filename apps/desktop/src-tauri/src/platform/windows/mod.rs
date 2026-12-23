//! The Windows arm of the platform-identity seam.

pub(crate) mod apartment;
pub(crate) mod app_identity;
pub(crate) mod assoc;
pub(crate) mod files;
mod keymenu;
pub(crate) mod registry;
pub(crate) mod shell;
mod stack;
mod version;
mod webview;

pub(crate) use app_identity::claim as claim_app_identity;
pub(crate) use stack::stack_use;
pub(crate) use webview::prepare_webview;

use super::PlatformCapabilities;
use super::PlatformConventions;
use super::conventions::{Desktop, conventions_on};

/// The Windows row: Microsoft's commit-button order, Alt access keys, today's in-window menu bar.
pub(crate) fn conventions() -> PlatformConventions {
    conventions_on(Desktop::Windows)
}

/// Each surface waits for its Windows backend, and the title bar stays native, so Snap Layouts
/// keep working. Image indexing doesn't ship on Windows.
pub(crate) fn capabilities() -> PlatformCapabilities {
    PlatformCapabilities {
        quick_look: false,
        get_info: false,
        ask_finder_to_trash: false,
        // Windows Terminal, PowerShell, and Command Prompt (`file_system/terminal/`).
        open_terminal_here: true,
        // The Shell's plain-text handlers, F4 through `IAssocHandler` (`file_system/text_editor/platform/windows.rs`).
        text_editor_choice: true,
        // TODO(#729, O4): the Shell's handlers can name a rule's app; until then no rules.
        open_with_rules: false,
        cloud_file_actions: false,
        color_tags: false,
        // No app menu: Quit is Cmdr's own command (File > Exit Cmdr), and there's nothing to hide.
        app_menu: false,
        services_menu: false,
        full_disk_access: false,
        finder_extension: false,
        reveal_handler: false,
        dock_pin: false,
        standard_function_keys: false,
        cli_command: false,
        overlay_title_bar: false,
        // Mica on Windows 11 (Tauri's `Effect::Mica`, which `#lib/child-window-material` adds to
        // every child window's effects), behind `MICA_BACKDROP`. Never on Windows 10: no backdrop
        // there, so a transparent child window showed the windows behind it (real Windows 10,
        // 2026-11-19).
        window_material: MICA_BACKDROP && super::windows_version::has_system_backdrop(cached_version()),
        image_indexing: false,
        // Windows asks nothing for the local network; its firewall prompt is its own thing.
        local_network_permission: false,
        // The bundled model runtime is the macOS ARM64 build only.
        local_ai: false,
        // Only NSDocument writes the `.sb-` files the filter knows.
        safe_save_files: false,
        // No LaunchServices: a folder named `X.app` is a folder.
        app_bundles: false,
        // `view.toggleFullScreen` (F11, View > Full screen).
        full_screen: true,
        // The bar is drawn in the page (D5), so View > Show menu bar can hide it.
        hideable_menu_bar: true,
        // The cask is the macOS distribution.
        homebrew_cask: false,
        // `RegisterHotKey` works for every app on the desktop.
        global_shortcuts: true,
        // The snapshot reads macOS's Mach VM map and malloc zones, which Windows has no
        // equivalent of; the footprint alone reaches the watchdog and the RAM gauge.
        memory_diagnostics: false,
        // `cmdr_fs::process_cpu`'s Toolhelp thread walk.
        cpu_diagnostics: true,
        mcp_http_door: crate::test_mode::E2E_HONORED,
    }
}

/// Whether child windows open see-through over Mica on Windows 11. The frontend asks for Mica
/// wherever it asks for a material, and `app-window-material.css` holds the Mica-tuned glass
/// tokens (#942, task 65), so this is the whole switch: `false` sends every Windows child window
/// back to opaque.
const MICA_BACKDROP: bool = true;

/// This Windows' version, read once (`version::read`).
fn cached_version() -> &'static super::windows_version::WindowsVersion {
    use std::sync::OnceLock;

    static VERSION: OnceLock<super::windows_version::WindowsVersion> = OnceLock::new();
    VERSION.get_or_init(version::read)
}

/// For example `Windows 10 Pro 22H2 (build 19045.6456)`.
pub(crate) fn os_version() -> String {
    super::windows_version::describe(cached_version())
}

/// Not macOS, so never at least any macOS version.
pub(crate) fn macos_at_least(_major: i64, _minor: i64) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_at_least_is_false() {
        assert!(!macos_at_least(10, 15));
    }
}
