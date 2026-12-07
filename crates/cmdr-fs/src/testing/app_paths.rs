//! App paths for a test's fixtures, read the way the app's doors read them, for every crate's
//! tests (the viewer's, the app's, the demo's).

use crate::app_path::{AppPathBuf, PathFlavor};

/// The app path a host hands a crate for a file a test made on local disk (a tempdir
/// fixture), crossed up once from the OS.
///
/// # Panics
///
/// When `native` is no app path (relative) or not Unicode text, which no fixture is.
#[cfg(cmdr_host)]
pub fn app_path_of_native(native: &std::path::Path) -> AppPathBuf {
    AppPathBuf::from_native_unicode(native).expect("a test fixture's path is an absolute Unicode native path")
}

/// The app path a host reads from wire `text` (a volume's own path, `adb://…/x`, `/x` on a
/// share), as the hosts' doors read it: the host's flavor, else POSIX.
///
/// # Panics
///
/// When `text` is no app path, which no test sends.
pub fn app_path_of_wire(text: &str) -> AppPathBuf {
    AppPathBuf::from_text(text)
        .or_else(|_| AppPathBuf::parse(text, PathFlavor::Posix))
        .expect("a test's wire path is an app path")
}
