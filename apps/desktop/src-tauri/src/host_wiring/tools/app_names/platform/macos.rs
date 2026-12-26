//! macOS names an app the way Finder shows it.

use futures_util::future::{BoxFuture, FutureExt};

/// The app `path` opens in by default.
pub(crate) fn default_for(path: String) -> BoxFuture<'static, Option<String>> {
    crate::file_system::open_with::default_app_name(path, false).boxed()
}

/// The app a stored app-picker value names, the way Finder shows it. A bundle id resolves through
/// LaunchServices; a "Choose an app…" path reads its bundle, or its filename once it's gone.
/// `None` when nothing on this Mac answers to it: the question then shows the raw id alone.
pub(crate) fn display_name(choice: &str) -> Option<String> {
    use crate::file_system::open_with::{installed_app_path, read_app_display_name};
    let path = std::path::Path::new(choice);
    if path.is_absolute() {
        if path.is_dir() {
            return Some(read_app_display_name(path));
        }
        return path.file_stem().map(|stem| stem.to_string_lossy().into_owned());
    }
    installed_app_path(choice).map(|app| read_app_display_name(&app))
}
