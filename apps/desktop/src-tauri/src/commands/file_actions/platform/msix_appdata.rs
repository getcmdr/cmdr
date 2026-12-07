//! Where File Explorer finds what a packaged (MSIX, the Microsoft Store's) Cmdr wrote under
//! AppData. New files and folders a packaged process creates under `AppData\Local` and
//! `AppData\Roaming` land in the package's private copy, `<LocalCache>\Local\…` and
//! `<LocalCache>\Roaming\…` (`<LocalCache>` is `%LOCALAPPDATA%\Packages\<family name>\LocalCache`),
//! and only the package sees them at the real path. Explorer runs outside the package, so a
//! reveal of Cmdr's data dir or logs there finds nothing, or an older NSIS install's stale copy
//! (#1467). `docs/notes/windows-port/store-distribution.md` § Capabilities and file system access.
//!
//! Text only, so it's tested on every OS; the Windows arm supplies the folders and checks the
//! redirected copy exists before taking it (an item that existed before the install is edited in
//! place, at the real path).

/// `path` as it sits in the package's private copy, when it's under `local_app_data` or
/// `roaming_app_data` (each the real folder, `C:\Users\…\AppData\Local` and `…\Roaming`), else
/// `None`. Nothing under `local_app_data\Packages` maps: that's every package's own storage, the
/// private copy included. Windows spelling: `\` separators, case-insensitive.
pub(crate) fn redirected(
    path: &str,
    local_app_data: &str,
    roaming_app_data: &str,
    local_cache: &str,
) -> Option<String> {
    if under(path, &format!("{}\\Packages", trim(local_app_data))).is_some() {
        return None;
    }
    let (kind, rest) = match under(path, local_app_data) {
        Some(rest) => ("Local", rest),
        None => ("Roaming", under(path, roaming_app_data)?),
    };
    let mut out = format!("{}\\{kind}", trim(local_cache));
    if !rest.is_empty() {
        out.push('\\');
        out.push_str(rest);
    }
    Some(out)
}

/// What follows `root` in `path` (no leading `\`), when `path` is `root` or inside it.
fn under<'a>(path: &'a str, root: &str) -> Option<&'a str> {
    let root = trim(root);
    if root.is_empty() {
        return None;
    }
    let head = path.get(..root.len())?;
    if !head.eq_ignore_ascii_case(root) {
        return None;
    }
    let tail = &path[root.len()..];
    match tail.strip_prefix('\\') {
        Some(rest) => Some(rest.trim_end_matches('\\')),
        None if tail.is_empty() => Some(""),
        // `…\Localfoo` is no child of `…\Local`.
        None => None,
    }
}

fn trim(folder: &str) -> &str {
    folder.trim_end_matches('\\')
}

#[cfg(test)]
mod tests {
    use super::redirected;

    const LOCAL: &str = r"C:\Users\test_user_1\AppData\Local";
    const ROAMING: &str = r"C:\Users\test_user_1\AppData\Roaming";
    const CACHE: &str = r"C:\Users\test_user_1\AppData\Local\Packages\Cmdr.Test_8wekyb3d8bbwe\LocalCache";

    fn map(path: &str) -> Option<String> {
        redirected(path, LOCAL, ROAMING, CACHE)
    }

    #[test]
    fn the_log_folder_under_local_app_data_maps_into_local_cache_local() {
        assert_eq!(
            map(r"C:\Users\test_user_1\AppData\Local\com.veszelovszki.cmdr\logs\cmdr.log").as_deref(),
            Some(
                r"C:\Users\test_user_1\AppData\Local\Packages\Cmdr.Test_8wekyb3d8bbwe\LocalCache\Local\com.veszelovszki.cmdr\logs\cmdr.log"
            )
        );
    }

    #[test]
    fn the_data_dir_under_roaming_maps_into_local_cache_roaming() {
        assert_eq!(
            map(r"c:\users\TEST_USER_1\appdata\roaming\com.veszelovszki.cmdr\").as_deref(),
            Some(
                r"C:\Users\test_user_1\AppData\Local\Packages\Cmdr.Test_8wekyb3d8bbwe\LocalCache\Roaming\com.veszelovszki.cmdr"
            )
        );
    }

    #[test]
    fn the_app_data_folders_themselves_map_to_their_roots() {
        assert_eq!(map(LOCAL).as_deref(), Some(&*format!(r"{CACHE}\Local")));
        assert_eq!(
            map(&format!(r"{ROAMING}\")).as_deref(),
            Some(&*format!(r"{CACHE}\Roaming"))
        );
    }

    #[test]
    fn anything_under_packages_stays_put() {
        assert_eq!(map(&format!(r"{CACHE}\Local\com.veszelovszki.cmdr")), None);
        assert_eq!(map(&format!(r"{LOCAL}\Packages\Other.App_1234\LocalState")), None);
    }

    #[test]
    fn paths_outside_app_data_or_beside_it_stay_put() {
        assert_eq!(map(r"C:\Users\test_user_1\Documents\notes.txt"), None);
        assert_eq!(map(r"C:\Users\test_user_1\AppData\LocalLow\something"), None);
        assert_eq!(map(r"C:\Users\test_user_1\AppData\Localfoo"), None);
        assert_eq!(map(r"D:\AppData\Local\x"), None);
    }
}
