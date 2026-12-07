//! NATIVE paths that reach a crate as text or an `OsString` from outside the app: an environment
//! variable, a tool's output (`hdiutil`), a hardcoded OS search folder, a database's or a log's
//! own sibling file. Their spelling is the OS's, so they name the native path as is.
//!
//! ❌ Never app text (a row's path, a pane's location, anything the frontend sent): that crosses
//! typed, through `AppPath::to_native`. One named door per kind keeps every native reading of
//! text greppable, so `app-path-std-bridge`'s text tripwire (`docs/specs/app-path-plan.md` §
//! "Keeping it that way") can tell it from app text turned into a `std::path` value. The app has
//! its own twin for its launch-time text (`apps/desktop/src-tauri/src/native_text.rs`).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// `text`, which the OS, a tool, or the code itself spelled natively, as the native path it names.
pub fn os_path(text: &str) -> &Path {
    Path::new(text)
}

/// `value`, an `OsString` the OS handed over or the code built from a native path (an
/// environment variable, a sibling file's name), as the native path it names.
pub fn os_path_buf(value: impl Into<OsString>) -> PathBuf {
    PathBuf::from(value.into())
}

/// The native path the environment variable `name` holds, `None` when it's unset or empty (an
/// empty one would read as a RELATIVE path, resolved against whatever the working folder is).
pub fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(os_path_buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unset_or_empty_variable_names_no_path() {
        assert_eq!(env_path("CMDR_NATIVE_TEXT_TEST_SURELY_UNSET"), None);
    }

    #[test]
    fn text_names_the_path_byte_for_byte() {
        assert_eq!(os_path("/a/b c").as_os_str(), "/a/b c");
        assert_eq!(os_path_buf("x.db-wal"), PathBuf::from("x.db-wal"));
    }
}
