//! Where a rule's app is now. The bundle id first, so the rule follows an app that an update
//! moved or renamed; the saved path second, for a bundle with no id or one LaunchServices doesn't
//! list (a copy on another disk). Neither found means the app is gone, and the open says so
//! rather than handing the file to whatever macOS would pick.

use std::path::{Path, PathBuf};

use crate::open_rules::RuleApp;

/// What resolving asks of the Mac, behind a seam so the order is testable anywhere.
pub(crate) trait AppLocator {
    /// Where LaunchServices would launch the app with this bundle id from, when that bundle is on
    /// this computer's own disk right now (not on another volume, not in the Trash).
    fn installed_bundle(&self, bundle_id: &str) -> Option<PathBuf>;
    /// Whether an app bundle (a folder) sits at this path right now.
    fn app_exists(&self, path: &Path) -> bool;
}

/// The app's current path, or `None` when it's gone.
pub(crate) fn resolve_app(app: &RuleApp, mac: &impl AppLocator) -> Option<PathBuf> {
    if let Some(found) = app.bundle_id.as_deref().and_then(|id| mac.installed_bundle(id)) {
        return Some(found);
    }
    (looks_like_an_app(&app.path) && mac.app_exists(&app.path)).then(|| app.path.clone())
}

/// An absolute path to a `.app`: the only kind of saved path a rule launches. Anything else came
/// from a hand-edited file, and `open -a` would read it as an app NAME to search for.
fn looks_like_an_app(path: &Path) -> bool {
    path.is_absolute()
        && path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("app"))
}
