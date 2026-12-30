//! A test's folder that won't open: an account without the rights gets that from the OS, and the root
//! account tests run as in a container never does.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::dir_read::hidden_loops::played::plain;
use crate::ignore_poison::IgnorePoison;
use crate::os_error::OsErrorClass;

static FOLDERS: Mutex<Vec<(PathBuf, i32)>> = Mutex::new(Vec::new());
/// How many there are, so the check costs one relaxed load while there is none.
static COUNT: AtomicUsize = AtomicUsize::new(0);

/// While held, every listing of the folder over an OS path ([`crate::dir_read`]) is refused as one that
/// the account has no rights to. The folder itself still stats, as such a one does.
#[must_use = "the folder opens again when the guard drops"]
pub struct UnreadableFolder(PathBuf);

impl UnreadableFolder {
    /// Refuses listing `dir`, a folder this test alone uses.
    pub fn at(dir: &Path) -> Self {
        let no_rights = OsErrorClass::AccessDenied.host_code();
        Self::answering(dir, no_rights.expect("every OS has a code for it"))
    }

    /// The same with an OS code of the test's own, for a failure that isn't about rights.
    pub fn answering(dir: &Path, code: i32) -> Self {
        let mut folders = FOLDERS.lock_ignore_poison();
        folders.push((dir.to_path_buf(), code));
        COUNT.store(folders.len(), Ordering::Relaxed);
        Self(dir.to_path_buf())
    }
}

impl Drop for UnreadableFolder {
    fn drop(&mut self) {
        let mut folders = FOLDERS.lock_ignore_poison();
        folders.retain(|(dir, _)| *dir != self.0);
        COUNT.store(folders.len(), Ordering::Relaxed);
    }
}

/// `Err` when a living [`UnreadableFolder`] refuses listing `dir`, whichever of Windows' two forms `dir`
/// comes in.
pub(crate) fn refuse_listing(dir: &Path) -> io::Result<()> {
    if COUNT.load(Ordering::Relaxed) == 0 {
        return Ok(());
    }
    let folders = FOLDERS.lock_ignore_poison();
    match folders.iter().find(|(held, _)| plain(held) == plain(dir)) {
        Some(&(_, code)) => Err(io::Error::from_raw_os_error(code)),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A test names its folder plainly, and a volume over it lists the same one as `\\?\C:\…`.
    #[test]
    fn a_folder_is_closed_in_either_of_windows_two_forms() {
        let (plain, verbatim) = (
            r"C:\scratch\unreadable-folder\closed",
            r"\\?\C:\scratch\unreadable-folder\closed",
        );
        for (held, listed) in [(plain, verbatim), (verbatim, plain), (plain, plain)] {
            let guard = UnreadableFolder::at(Path::new(held));
            let refused = refuse_listing(Path::new(listed)).expect_err(listed);
            assert_eq!(OsErrorClass::of_io(&refused), Some(OsErrorClass::AccessDenied));
            assert!(refuse_listing(Path::new(r"C:\scratch\unreadable-folder\open")).is_ok());
            drop(guard);
            assert!(refuse_listing(Path::new(listed)).is_ok(), "{held} opens again");
        }
    }
}
