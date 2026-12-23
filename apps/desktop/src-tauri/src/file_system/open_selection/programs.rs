//! Which files run when opened, per OS: the ones Enter on a selection leaves closed, because a
//! program starts on its own Enter, with whatever its OS asks first (Gatekeeper, SmartScreen, a
//! UAC prompt). Pure, so every OS's rules are tested on every OS.

#![cfg_attr(not(test), allow(dead_code, reason = "each OS's build asks its own rule only"))]

use crate::platform::windows_assoc_rules::runs_when_opened;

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

/// Windows types that are scripts to the system and source files to a developer: which one
/// depends on the app they're set to open in.
const WINDOWS_SCRIPTS: &[&str] = &["js", "jse", "ps1", "vbe", "vbs", "ws", "wsf", "wsh"];

/// The programs, without `.exe`, that run what they're handed.
const WINDOWS_SCRIPT_HOSTS: &[&str] = &[
    "autohotkey",
    "autohotkey32",
    "autohotkey64",
    "autohotkeyu64",
    "bash",
    "cmd",
    "cscript",
    "git-bash",
    "java",
    "javaw",
    "mshta",
    "node",
    "perl",
    "powershell",
    "pwsh",
    "py",
    "python",
    "pythonw",
    "pyw",
    "ruby",
    "rubyw",
    "wperl",
    "wscript",
];

/// Whether Windows runs a file with this extension. `app` is the default app's program path, or a
/// packaged app's id.
pub(super) fn runs_on_windows(extension: Option<&str>, app: Option<&str>) -> bool {
    let host = app.is_some_and(is_script_host);
    if host {
        return true;
    }
    let source_file = app.is_some() && is_one_of(extension, WINDOWS_SCRIPTS);
    !source_file && extension.is_some_and(runs_when_opened)
}

fn is_script_host(app: &str) -> bool {
    let name = app.rsplit(['\\', '/']).next().unwrap_or(app).to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    // Python from the Microsoft Store is a packaged app, so its id is no path.
    WINDOWS_SCRIPT_HOSTS.contains(&name) || name.starts_with("pythonsoftwarefoundation.")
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

    #[test]
    fn windows_runs_programs_whatever_app_they_name() {
        for extension in ["exe", "bat", "msi", "lnk", "reg"] {
            assert!(runs_on_windows(Some(extension), None), "{extension}");
            assert!(
                runs_on_windows(Some(extension), Some(r"C:\x\editor.exe")),
                "{extension}"
            );
        }
        assert!(!runs_on_windows(Some("pdf"), Some(r"C:\x\reader.exe")));
        assert!(!runs_on_windows(None, None));
    }

    #[test]
    fn a_script_runs_on_windows_unless_an_editor_opens_it() {
        assert!(runs_on_windows(Some("js"), Some(r"C:\Windows\System32\WScript.exe")));
        assert!(
            runs_on_windows(Some("js"), None),
            "no known app: assume the script host"
        );
        assert!(!runs_on_windows(Some("js"), Some(r"C:\Code\Code.exe")));
        assert!(runs_on_windows(Some("py"), Some(r"C:\Windows\py.exe")));
        assert!(runs_on_windows(
            Some("py"),
            Some("PythonSoftwareFoundation.Python.3.13_qbz5n2kfra8p0!Python")
        ));
        assert!(!runs_on_windows(Some("py"), Some(r"C:\Code\Code.exe")));
        assert!(runs_on_windows(Some("jar"), Some(r"C:\Java\bin\javaw.exe")));
    }
}
