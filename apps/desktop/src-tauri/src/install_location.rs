//! Whether the running copy of Cmdr sits somewhere it's safe to point other things at.
//!
//! Two features ask exactly this, and they must not disagree:
//!
//! - `dock/` pins a tile, which is dead the moment the copy it names moves.
//! - `reveal/` writes our bundle id into the machine-wide `NSFileViewer` key, and a copy that
//!   gets deleted leaves that key dangling: macOS does NOT fall back to Finder, so "Show in
//!   Finder" silently stops working in every app (measured on macOS 26.6, 2026-09-09).
//!
//! Both dangers are the same danger — a copy that's about to move or be thrown away — so the rule
//! lives here once.
//!
//! ❌ Not the same question as `updater::platform::macos::bundle_location::classify`, which asks whether an update
//! can be WRITTEN into the bundle. A copy in `~/Applications` is writable and installed; a copy on
//! a mounted disk image is neither.
//!
//! Which `.app` bundle this process runs from ([`running_bundle`]) lives here too, for everyone who
//! has to know.

use std::path::{Path, PathBuf};

/// The name of an Applications folder, in both places one is allowed to live.
const APPLICATIONS: &str = "Applications";

/// Whether the bundle at `bundle_path` sits in an Applications folder: `/Applications`, or the
/// current user's `~/Applications` (`home`).
///
/// Anywhere else, we stay quiet. `~/Downloads`, a mounted disk image, and Gatekeeper's
/// translocated `…/AppTranslocation/<uuid>/d/Cmdr.app` shadow copy are all places a copy is about
/// to move away from.
///
/// Nested is fine (`/Applications/Utilities/Cmdr.app`): people organize their Applications folder,
/// and a bundle under one is still installed. Comparison is component-wise, so `/ApplicationsOld`
/// isn't an Applications folder.
pub fn in_an_applications_folder(bundle_path: &Path, home: Option<&Path>) -> bool {
    if bundle_path.starts_with(Path::new("/").join(APPLICATIONS)) {
        return true;
    }
    home.is_some_and(|home| bundle_path.starts_with(home.join(APPLICATIONS)))
}

/// Whether THIS process is running from a bundle in an Applications folder.
///
/// A copy that isn't a `.app` at all (a dev build out of `target/`) answers `false` for the same
/// reason a copy in `~/Downloads` does: nothing should point at it.
pub fn running_copy_is_installed() -> bool {
    running_bundle().is_ok_and(|bundle| in_an_applications_folder(&bundle, dirs::home_dir().as_deref()))
}

/// Finds the running app's `.app` bundle path by walking up from `current_exe()`.
///
/// One lookup for everyone who has to know what this copy is: the updater, `dock/`, `cli/`, and
/// `analytics/`.
pub(crate) fn running_bundle() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("Couldn't get current exe: {e}"))?;
    find_app_bundle_above(&exe).ok_or_else(|| format!("Couldn't find .app bundle in path: {}", exe.display()))
}

/// Pure walk: returns the closest ancestor of `start` whose own segment ends in `.app`,
/// or `None` if no such ancestor exists. Split out from [`running_bundle`] so it can
/// be unit-tested without touching `current_exe()`.
fn find_app_bundle_above(start: &Path) -> Option<PathBuf> {
    let mut path = start;
    while path.parent().is_some() {
        if path.extension().is_some_and(|ext| ext == "app") {
            return Some(path.to_path_buf());
        }
        path = path.parent()?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> PathBuf {
        PathBuf::from("/Users/test_user_12")
    }

    #[test]
    fn a_bundle_in_the_system_applications_folder_counts() {
        assert!(in_an_applications_folder(
            Path::new("/Applications/Cmdr.app"),
            Some(&home())
        ));
    }

    #[test]
    fn a_bundle_in_the_users_own_applications_folder_counts() {
        assert!(in_an_applications_folder(
            Path::new("/Users/test_user_12/Applications/Cmdr.app"),
            Some(&home())
        ));
    }

    #[test]
    fn a_bundle_nested_under_an_applications_folder_counts() {
        assert!(in_an_applications_folder(
            Path::new("/Applications/Utilities/Cmdr.app"),
            Some(&home())
        ));
    }

    #[test]
    fn a_bundle_in_downloads_does_not_count() {
        assert!(!in_an_applications_folder(
            Path::new("/Users/test_user_12/Downloads/Cmdr.app"),
            Some(&home())
        ));
    }

    #[test]
    fn a_translocated_bundle_does_not_count() {
        // Gatekeeper runs a freshly-downloaded app from a read-only shadow copy. Anything
        // pointing there is dead the moment the quarantine clears.
        assert!(!in_an_applications_folder(
            Path::new("/private/var/folders/hz/x/T/AppTranslocation/1E2D/d/Cmdr.app"),
            Some(&home())
        ));
    }

    #[test]
    fn a_folder_merely_starting_with_applications_does_not_count() {
        assert!(!in_an_applications_folder(
            Path::new("/ApplicationsOld/Cmdr.app"),
            Some(&home())
        ));
    }

    #[test]
    fn another_users_applications_folder_does_not_count() {
        assert!(!in_an_applications_folder(
            Path::new("/Users/sam/Applications/Cmdr.app"),
            Some(&home())
        ));
    }

    #[test]
    fn a_dev_build_running_out_of_target_does_not_count() {
        assert!(!in_an_applications_folder(
            Path::new("/Users/test_user_12/code/cmdr/target/release/Cmdr.app"),
            Some(&home())
        ));
    }

    #[test]
    fn the_system_applications_folder_still_counts_without_a_home() {
        assert!(in_an_applications_folder(Path::new("/Applications/Cmdr.app"), None));
    }

    #[test]
    fn a_user_applications_bundle_does_not_count_without_a_home() {
        // No home means we can't tell whose `~/Applications` this is, so we don't guess.
        assert!(!in_an_applications_folder(
            Path::new("/Users/test_user_12/Applications/Cmdr.app"),
            None
        ));
    }

    #[test]
    fn the_test_binary_is_not_an_installed_copy() {
        // The suite runs out of `target/`, with no `.app` ancestor. Every feature gated on this
        // is therefore off in development without anything having to remember to switch it off.
        assert!(!running_copy_is_installed());
    }

    #[test]
    fn find_app_bundle_above_returns_bundle_for_installed_layout() {
        let exe = Path::new("/Applications/Cmdr.app/Contents/MacOS/Cmdr");
        assert_eq!(
            find_app_bundle_above(exe),
            Some(PathBuf::from("/Applications/Cmdr.app"))
        );
    }

    #[test]
    fn find_app_bundle_above_returns_bundle_for_user_applications_layout() {
        let exe = Path::new("/Users/test_user_12/Applications/Cmdr.app/Contents/MacOS/Cmdr");
        assert_eq!(
            find_app_bundle_above(exe),
            Some(PathBuf::from("/Users/test_user_12/Applications/Cmdr.app"))
        );
    }

    #[test]
    fn find_app_bundle_above_returns_none_for_dev_target_layout() {
        // Regression for the noisy auto-error-reports observed in v0.21.0: dev builds run from
        // `target/<triple>/release/Cmdr` have no `.app` ancestor, so the installer can't possibly
        // succeed. The wrapping `is_running_from_app_bundle()` gate uses exactly this distinction.
        let exe = Path::new("/Users/test_user_12/code/cmdr/target/aarch64-apple-darwin/release/Cmdr");
        assert_eq!(find_app_bundle_above(exe), None);
    }

    #[test]
    fn find_app_bundle_above_returns_none_for_worktree_target_layout() {
        let exe = Path::new(
            "/Users/test_user_12/code/cmdr/.claude/worktrees/feature/target/aarch64-apple-darwin/release/Cmdr",
        );
        assert_eq!(find_app_bundle_above(exe), None);
    }
}
