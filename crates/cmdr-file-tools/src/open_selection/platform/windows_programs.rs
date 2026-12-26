//! Which files run when opened on Windows, for `../programs.rs`' reason. Pure, so its tests run on
//! every OS.

use cmdr_os_shell::platform::windows_assoc_rules::runs_when_opened;

/// Windows types that are scripts to the system and source files to a developer: which one
/// depends on the app they're set to open in, and with no word on that app, they run.
const WINDOWS_SCRIPTS: &[&str] = &[
    "ahk", "jar", "jnlp", "js", "jse", "pl", "ps1", "py", "pyc", "pyw", "pyz", "rb", "rbw", "sh", "vbe", "vbs", "ws",
    "wsf", "wsh",
];

/// The programs that run what they're handed, without `.exe` and the version some carry at the end
/// (`python3.13`, `AutoHotkeyU64`).
const WINDOWS_SCRIPT_HOSTS: &[&str] = &[
    "autohotkey",
    "autohotkeya",
    "autohotkeyu",
    "autohotkeyux",
    "autoit",
    "bash",
    "cmd",
    "cscript",
    "git-bash",
    "java",
    "javaw",
    "javaws",
    "lua",
    "mshta",
    "node",
    "perl",
    "php",
    "powershell",
    "pwsh",
    "py",
    "python",
    "pythonw",
    "pyw",
    "ruby",
    "rubyw",
    "sh",
    "wlua",
    "wperl",
    "wscript",
    "wsl",
];

/// Whether Windows runs a file with this extension. `app` is the default app's program path, or a
/// packaged app's id.
pub(super) fn runs_on_windows(extension: Option<&str>, app: Option<&str>) -> bool {
    let host = app.is_some_and(is_script_host);
    if host {
        return true;
    }
    extension.is_some_and(|extension| {
        let script = WINDOWS_SCRIPTS
            .iter()
            .any(|known| known.eq_ignore_ascii_case(extension));
        if script {
            app.is_none()
        } else {
            runs_when_opened(extension)
        }
    })
}

fn is_script_host(app: &str) -> bool {
    let name = app.rsplit(['\\', '/']).next().unwrap_or(app).to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    // Python from the Microsoft Store is a packaged app, so its id is no path.
    let unversioned = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    WINDOWS_SCRIPT_HOSTS.contains(&unversioned) || name.starts_with("pythonsoftwarefoundation.")
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn a_script_host_is_known_with_a_version_in_its_name() {
        for host in [
            r"C:\Python313\python3.13.exe",
            r"C:\Python313\pythonw.exe",
            r"C:\Program Files\AutoHotkey\v2\AutoHotkey64.exe",
            r"C:\Program Files\AutoHotkey\UX\AutoHotkeyUX.exe",
            r"C:\php8\php.exe",
            r"C:\Git\bin\sh.exe",
        ] {
            assert!(runs_on_windows(Some("x"), Some(host)), "{host}");
        }
        for editor in [r"C:\x\notepad2.exe", r"C:\x\pycharm64.exe", r"C:\x\SciTE.exe"] {
            assert!(!runs_on_windows(Some("py"), Some(editor)), "{editor}");
        }
    }

    /// The Shell's default verb opens it, and no app is named: a script may run, so it does.
    #[test]
    fn a_script_with_no_known_app_counts_as_running() {
        for extension in ["py", "PYW", "rb", "ahk", "jar", "sh", "vbs"] {
            assert!(runs_on_windows(Some(extension), None), "{extension}");
        }
    }
}
