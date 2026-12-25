//! What only Windows has about a launch, as data: the pipe's name, and Explorer's paths turned into
//! what the reveal door takes. Pure, so every host tests it.

use std::path::{Path, PathBuf};

use cmdr_fs::app_path::{AppPathBuf, PathFlavor};

/// The pipe a Cmdr on `data_dir` listens on.
///
/// One per data dir, the instance lock's own unit (`crate::instance_lock`), so a dev build, a
/// worktree build, and the installed app each answer only their own launches. Hashed, because
/// a pipe name can't hold a path's `\`; lowercased first, since Windows paths are
/// case-insensitive and Explorer and the jump list may spell the same dir two ways.
pub(crate) fn pipe_name(data_dir: &Path) -> String {
    let key = data_dir.to_string_lossy().to_lowercase();
    let digest = <sha2::Sha256 as sha2::Digest>::digest(key.as_bytes());
    let hex: String = digest.iter().take(16).map(|byte| format!("{byte:02x}")).collect();
    format!(r"\\.\pipe\cmdr-shell-open-{hex}")
}

/// The paths of a `ShellRequest::Open`, as the reveal door takes them: native, as Explorer
/// handed them over (the door crosses each to an app path when it moves the pane). Only a path
/// that names a place as an app path would is kept: a relative or drive-relative one, or a
/// device namespace, is dropped, and the count dropped comes back for the log.
pub(crate) fn reveal_paths(native: &[String]) -> (Vec<PathBuf>, usize) {
    let mut refused = 0;
    let paths = native
        .iter()
        .filter_map(|native| {
            let units: Vec<u16> = native.encode_utf16().collect();
            if AppPathBuf::from_native_windows(&units, PathFlavor::Windows).is_ok() {
                Some(PathBuf::from(native))
            } else {
                refused += 1;
                None
            }
        })
        .collect();
    (paths, refused)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pipe_is_per_data_dir_and_ignores_case() {
        let a = pipe_name(Path::new(r"C:\Users\test_user_1\AppData\Roaming\com.veszelovszki.cmdr"));
        let b = pipe_name(Path::new(r"c:\users\TEST_USER_1\appdata\roaming\com.veszelovszki.cmdr"));
        let dev = pipe_name(Path::new(
            r"C:\Users\test_user_1\AppData\Roaming\com.veszelovszki.cmdr-dev",
        ));
        assert_eq!(a, b);
        assert_ne!(a, dev);
        assert!(a.starts_with(r"\\.\pipe\cmdr-shell-open-"));
        assert!(!a["\\\\.\\pipe\\".len()..].contains('\\'));
    }

    #[test]
    fn absolute_windows_paths_stay_as_explorer_spelled_them() {
        let given = [r"C:\Users\test_user_1", r"C:\", r"\\testnas.local\share\x"];
        let (paths, refused) = reveal_paths(&given.map(ToString::to_string));
        let kept: Vec<&str> = paths.iter().filter_map(|path| path.to_str()).collect();
        assert_eq!(kept, given);
        assert_eq!(refused, 0);
    }

    #[test]
    fn reveal_paths_drop_what_isnt_an_absolute_windows_path() {
        let (paths, refused) = reveal_paths(&[
            "relative".to_string(),
            "C:drive-relative".to_string(),
            r"\\.\PhysicalDrive0".to_string(),
            r"D:\ok".to_string(),
        ]);
        assert_eq!(paths, vec![PathBuf::from(r"D:\ok")]);
        assert_eq!(refused, 3);
    }
}
