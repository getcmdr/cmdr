//! The macOS arm of the platform-identity seam.

use super::PlatformCapabilities;
use super::PlatformConventions;
use super::StackUse;
use super::conventions::{Desktop, conventions_on};

/// The macOS row: Apple's alert layout and keys, the system menu bar, VoiceOver.
pub(crate) fn conventions() -> PlatformConventions {
    conventions_on(Desktop::Macos)
}

/// Everything: each surface was built on a macOS API (Quick Look, `NSWorkspace`, File Provider,
/// TCC, the Finder Sync extension, LaunchServices, the overlay title bar of
/// `tauri.macos.conf.json`, Vision and Core ML for images).
pub(crate) fn capabilities() -> PlatformCapabilities {
    PlatformCapabilities {
        quick_look: true,
        get_info: true,
        ask_finder_to_trash: true,
        open_terminal_here: true,
        text_editor_choice: true,
        open_with_rules: true,
        cloud_file_actions: true,
        color_tags: true,
        app_menu: true,
        services_menu: true,
        full_disk_access: true,
        finder_extension: true,
        reveal_handler: true,
        dock_pin: true,
        standard_function_keys: true,
        cli_command: true,
        overlay_title_bar: true,
        // `NSVisualEffectView` behind the child windows.
        window_material: true,
        image_indexing: true,
        local_network_permission: true,
        local_ai: true,
        safe_save_files: true,
        app_bundles: true,
        full_screen: true,
        // The bar is the system's, so there's nothing of Cmdr's to hide.
        hideable_menu_bar: false,
        homebrew_cask: true,
        global_shortcuts: true,
        // The Mach queries behind the memory map (`task_info`, `mach_vm_region`).
        memory_diagnostics: true,
        // `proc_pidinfo` per thread (`cmdr_fs::process_cpu`).
        cpu_diagnostics: true,
        mcp_http_door: crate::test_mode::E2E_HONORED,
    }
}

/// `macOS <version>` from `sw_vers -productVersion`, or `macOS (unknown version)`.
pub(crate) fn os_version() -> String {
    if let Ok(output) = std::process::Command::new("sw_vers").arg("-productVersion").output() {
        let version = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !version.is_empty() {
            return format!("macOS {version}");
        }
    }
    "macOS (unknown version)".to_string()
}

/// Reads `NSProcessInfo.operatingSystemVersion` (macOS 10.10), cached: the answer can't change
/// while the process runs, and callers sit on menu-build paths.
pub(crate) fn macos_at_least(major: i64, minor: i64) -> bool {
    use objc2_foundation::NSProcessInfo;
    use std::sync::OnceLock;

    static RUNNING: OnceLock<(i64, i64)> = OnceLock::new();
    let (running_major, running_minor) = *RUNNING.get_or_init(|| {
        let version = NSProcessInfo::processInfo().operatingSystemVersion();
        (version.majorVersion as i64, version.minorVersion as i64)
    });
    (running_major, running_minor) >= (major, minor)
}

/// Nothing to set: a bare WKWebView has no browser keys of its own (reload, find, and print are a
/// host app's menu items, and Cmdr's menus bind what it wants).
pub(crate) fn prepare_webview(_webview: &tauri::Webview<tauri::Wry>) {}

/// Nothing to claim: the bundle's `Info.plist` identifier is Cmdr's identity already.
pub(crate) fn claim_app_identity(_identifier: &str) {}

/// Not read: macOS gives the main thread 8 MB, eight times what Windows does.
pub(crate) fn stack_use() -> Option<StackUse> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_at_least_brackets_the_running_version() {
        // Every Mac that can build this is past the bundle's floor, and none is
        // running macOS 99. Anything else would mean the probe read garbage.
        assert!(macos_at_least(10, 15));
        assert!(macos_at_least(11, 0));
        assert!(!macos_at_least(99, 0));
    }
}
