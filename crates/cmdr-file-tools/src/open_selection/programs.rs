//! Which files run when opened on macOS and Linux (`platform/windows_programs.rs` has Windows): the
//! ones Enter on a selection leaves closed, because a program starts on its own Enter, with
//! whatever its OS asks first (Gatekeeper, SmartScreen, a UAC prompt). Pure, so both are tested on
//! every OS.

#![cfg_attr(not(test), allow(dead_code, reason = "each OS's build asks its own rule only"))]

fn is_one_of(extension: Option<&str>, known: &[&str]) -> bool {
    extension.is_some_and(|extension| known.iter().any(|known| known.eq_ignore_ascii_case(extension)))
}

/// Windows programs, which Wine, CrossOver, and Parallels register an app for off Windows.
const FOREIGN_PROGRAMS: &[&str] = &["bat", "cmd", "com", "exe", "lnk", "msi", "msp", "pif", "scr"];

/// macOS: Terminal's own scripts and its window settings (which may name a command to run), Java
/// apps, Automator's, and the link files that can point at a program.
const RUNS_ON_MACOS: &[&str] = &[
    "action", "app", "command", "fileloc", "inetloc", "jar", "jnlp", "terminal", "tool", "workflow",
];

/// macOS apps beside the terminals Cmdr's own setting knows (`crates/cmdr-file-tools/src/terminal/`) that run what
/// they're handed: more terminals, and python.org's Python Launcher, which takes `.py`.
const MACOS_RUNNERS: &[&str] = &[
    "co.zeit.hyper",
    "net.kovidgoyal.kitty",
    "org.alacritty",
    "org.python.pythonlauncher",
];

/// Whether the macOS app with this bundle id, no terminal Cmdr's setting knows, runs its files.
pub(super) fn macos_app_runs_its_files(bundle_id: &str) -> bool {
    MACOS_RUNNERS.iter().any(|known| known.eq_ignore_ascii_case(bundle_id))
}

/// Whether macOS runs a file with this extension. `app_runs_files`: the app it goes to runs what
/// it's handed, whatever its name, as a terminal does (a shell script, or an executable with no
/// extension).
pub(super) fn runs_on_macos(extension: Option<&str>, app_runs_files: bool) -> bool {
    app_runs_files || is_one_of(extension, RUNS_ON_MACOS) || is_one_of(extension, FOREIGN_PROGRAMS)
}

/// Linux: desktop entries, self-contained apps and installers, and Java apps. A shell script isn't
/// here: its default app is a text editor.
const RUNS_ON_LINUX: &[&str] = &["appimage", "desktop", "jar", "jnlp", "run"];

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
    fn python_launcher_and_every_terminal_run_their_files() {
        for app in ["org.python.PythonLauncher", "net.kovidgoyal.kitty"] {
            assert!(macos_app_runs_its_files(app), "{app}");
        }
        assert!(!macos_app_runs_its_files("org.python.IDLE"));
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
