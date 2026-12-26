//! Get Info: opens Finder's Get Info window for a file.
//!
//! macOS has no public API for that window, so Cmdr asks Finder over AppleScript
//! through a spawned `osascript`. macOS counts that as Cmdr controlling Finder
//! (Privacy & Security > Automation, `kTCCServiceAppleEvents`) and attributes it to
//! Cmdr as the responsible process: the first Get Info shows the "Cmdr wants access
//! to control Finder" prompt, carrying `NSAppleEventsUsageDescription` from
//! `Info.plist` as its reason.
//!
//! Why `osascript` and never an in-process Apple Event: under the hardened runtime,
//! tccd refuses an in-process sender without the
//! `com.apple.security.automation.apple-events` entitlement and never prompts,
//! while `osascript` carries Apple's own prompting entitlement, so the prompt shows
//! and Cmdr's bundle stays entitlement-free (`Entitlements.plist`). (verified on
//! macOS 27.0 with a hardened, entitlement-free probe app spawning `osascript`,
//! tccd log "promptPolicy = 2" plus "Prompting for access to indirect object
//! Finder", 2026-10-08)
//!
//! Once the user has said no, every later `osascript` ask dies with -1743 and no
//! window, which nothing would ever report. So `open_get_info` (macOS-only, hence no
//! doc link: Linux rustdoc can't resolve it) first reads the stored answer without
//! prompting (`cmdr_fs::finder_automation`, shared with the trash's Finder route),
//! and returns [`GetInfoError::AutomationDenied`] for the frontend to explain.

/// Why `open_get_info` couldn't ask Finder for the window.
#[expect(
    missing_docs,
    reason = "a doc comment here lands in `bindings.ts`, and the names say it"
)]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type, thiserror::Error)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum GetInfoError {
    /// The user turned off Cmdr's control of Finder (System Settings > Privacy &
    /// Security > Automation), so macOS would drop the ask without a word.
    #[error("automation of Finder is turned off")]
    AutomationDenied,
    /// `osascript` couldn't be spawned. Carries the OS errno where there is one, so
    /// nothing has to read the message.
    #[error("osascript launch refused (errno {errno:?})")]
    LaunchRefused { errno: Option<i32> },
    /// The ask didn't finish inside the command's deadline.
    #[error("timed out")]
    TimedOut,
}

/// Asks Finder to open its Get Info window for `path`, unless the user has turned
/// that off. Returns once `osascript` is spawned; the window (or the first-time
/// prompt) appears on its own.
#[cfg(target_os = "macos")]
pub fn open_get_info(path: &std::path::Path) -> Result<(), GetInfoError> {
    use cmdr_fs::finder_automation::{FinderAutomation, finder_automation};

    if finder_automation() == FinderAutomation::Denied {
        log::info!(target: "get_info", "Finder automation is turned off for Cmdr, so not asking Finder");
        return Err(GetInfoError::AutomationDenied);
    }

    ask_finder_for_info_window(path)
}

/// In an E2E build, says what it would do and leaves Finder alone: Finder would take the front
/// position (blanking the capture's shots) and write a `.DS_Store` into the fixture tree.
#[cfg(all(target_os = "macos", feature = "playwright-e2e"))]
fn ask_finder_for_info_window(_path: &std::path::Path) -> Result<(), GetInfoError> {
    log::info!(target: "get_info", "[mock] Finder not asked for a Get Info window");
    Ok(())
}

#[cfg(all(target_os = "macos", not(feature = "playwright-e2e")))]
fn ask_finder_for_info_window(path: &std::path::Path) -> Result<(), GetInfoError> {
    // The path goes in as an argument via `on run argv`, never spliced into the
    // script text, so a quote in a filename can't inject AppleScript.
    let script = r#"on run argv
        tell application "Finder"
            activate
            open information window of (POSIX file (item 1 of argv) as alias)
        end tell
    end run"#;

    std::process::Command::new("osascript")
        .arg("-e")
        .arg(script)
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| GetInfoError::LaunchRefused {
            errno: e.raw_os_error(),
        })
}
