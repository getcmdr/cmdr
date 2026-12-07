//! The Windows arm of the platform-identity seam.

pub(crate) mod apartment;
pub(crate) mod assoc;
pub(crate) mod files;
mod keymenu;
pub(crate) mod registry;
pub(crate) mod shell;
mod version;
mod webview;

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
        // Windows Terminal, PowerShell, and Command Prompt (`file_system/terminal/`).
        open_terminal_here: true,
        // The Shell's plain-text handlers, F4 through `IAssocHandler` (`file_system/text_editor/platform/windows.rs`).
        text_editor_choice: true,
        cloud_file_actions: false,
        color_tags: false,
        // No app menu: Quit is Cmdr's own command (File > Exit Cmdr), and there's nothing to hide.
        app_menu: false,
        services_menu: false,
        full_disk_access: false,
        finder_extension: false,
        reveal_handler: false,
        dock_pin: false,
        cli_command: false,
        overlay_title_bar: false,
        // Tauri's Mica and Acrylic effects aren't wired, so a transparent child window showed
        // the windows behind it (real Windows 10, 2026-11-19).
        window_material: false,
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
    }
}

/// For example `Windows 10 Pro 22H2 (build 19045.6456)`, read once and cached
/// (`version::read`).
pub(crate) fn os_version() -> String {
    use std::sync::OnceLock;

    static DESCRIBED: OnceLock<String> = OnceLock::new();
    DESCRIBED
        .get_or_init(|| super::windows_version::describe(&version::read()))
        .clone()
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
