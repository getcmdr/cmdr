//! Which files run when opened on macOS and Linux (`platform/windows_programs.rs` has Windows): the ones Enter on a selection leaves closed, because a
//! program starts on its own Enter, with whatever its OS asks first (Gatekeeper, SmartScreen, a
//! UAC prompt). Pure, so both are tested on every OS.

#![cfg_attr(not(test), allow(dead_code, reason = "each OS's build asks its own rule only"))]

fn is_one_of(extension: Option<&str>, known: &[&str]) -> bool {
    extension.is_some_and(|extension| known.iter().any(|known| known.eq_ignore_ascii_case(extension)))
}

/// Windows programs, which Wine, CrossOver, and Parallels register an app for off Windows.
const FOREIGN_PROGRAMS: &[&str] = &["bat", "cmd", "com", "exe", "lnk", "msi", "pif", "scr"];

/// macOS: Terminal's own scripts and its window settings (which may name a command to run), Java
/// apps, Automator's, and the link files that can point at a program.
const RUNS_ON_MACOS: &[&str] = &[
    "action", "app", "command", "fileloc", "inetloc", "jar", "terminal", "tool", "workflow",
];

/// Whether macOS runs a file with this extension. `app_is_terminal`: the app it goes to is a
/// terminal, which runs what it's handed, whatever its name (a shell script, or an executable
/// with no extension).
pub(super) fn runs_on_macos(extension: Option<&str>, app_is_terminal: bool) -> bool {
    app_is_terminal || is_one_of(extension, RUNS_ON_MACOS) || is_one_of(extension, FOREIGN_PROGRAMS)
}

/// Linux: desktop entries, self-contained apps and installers, and Java apps. A shell script isn't
/// here: its default app is a text editor.
const RUNS_ON_LINUX: &[&str] = &["appimage", "desktop", "jar", "run"];

/// Whether Linux runs a file with this extension.
pub(super) fn runs_on_linux(extension: Option<&str>) -> bool {
    is_one_of(extension, RUNS_ON_LINUX) || is_one_of(extension, FOREIGN_PROGRAMS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_runs_terminal_scripts_and_whatever_goes_to_a_terminal() {
        assert!(runs_on_macos(Some("command"), false));
        assert!(runs_on_macos(Some("JAR"), false));
        assert!(
            runs_on_macos(None, true),
            "an executable with no extension opens in Terminal"
        );
        assert!(runs_on_macos(Some("sh"), true));
        assert!(!runs_on_macos(Some("sh"), false), "a script in a text editor is text");
        assert!(!runs_on_macos(Some("mkv"), false));
        assert!(!runs_on_macos(None, false));
    }

    #[test]
    fn a_windows_program_runs_off_windows_too() {
        assert!(runs_on_macos(Some("exe"), false));
        assert!(runs_on_linux(Some("exe")));
    }

    #[test]
    fn linux_runs_desktop_entries_and_app_images() {
        for extension in ["desktop", "AppImage", "run", "jar"] {
            assert!(runs_on_linux(Some(extension)), "{extension}");
        }
        for extension in ["sh", "py", "pdf"] {
            assert!(!runs_on_linux(Some(extension)), "{extension}");
        }
    }
}
