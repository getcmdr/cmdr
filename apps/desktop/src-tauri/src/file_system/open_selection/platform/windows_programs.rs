//! Which files run when opened on Windows, for `../programs.rs`' reason. Pure, so its tests run on
//! every OS.

use crate::platform::windows_assoc_rules::runs_when_opened;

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
    let source_file = app.is_some()
        && extension.is_some_and(|extension| {
            WINDOWS_SCRIPTS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(extension))
        });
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
