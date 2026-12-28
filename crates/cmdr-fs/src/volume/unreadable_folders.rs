//! The folders a copy scan went on without, because the account may not open them: what a scan hangs on
//! its [`ScanBoundary`](super::ScanBoundary) when its owner would rather carry the rest over than stop
//! (`crates/cmdr-operations/src/carry_on.rs`). A scan without one fails on the first such folder.

use std::sync::Mutex;

use crate::app_path::{AppPath, AppPathBuf};
use crate::ignore_poison::IgnorePoison;

use super::VolumeError;

/// Which folders wouldn't open, by the caller's own path, in the order the walk met them.
// DEFAULT-OK: a scan that hasn't met one.
#[derive(Debug, Default)]
pub struct UnreadableFolders(Mutex<Vec<AppPathBuf>>);

impl UnreadableFolders {
    /// Whether the scan goes on without what's in the `folder` whose listing failed with `error`, which
    /// is then noted. ❗ Only for a missing permission, which is the folder's own: any other failure may
    /// be about the whole volume.
    pub fn goes_on_without(&self, folder: &AppPath, error: &VolumeError) -> bool {
        let is_its_own = matches!(error, VolumeError::PermissionDenied { .. });
        if is_its_own {
            self.0.lock_ignore_poison().push(folder.to_owned());
        }
        is_its_own
    }

    /// The folders so far.
    pub fn met(&self) -> Vec<AppPathBuf> {
        self.0.lock_ignore_poison().clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ❗ A volume that fails to list one folder may be failing altogether.
    #[test]
    fn only_a_missing_right_is_the_folders_own() {
        let unreadable = UnreadableFolders::default();
        let folder = crate::app_path!("/top/closed");
        let others = [
            VolumeError::NotFound("/top/closed".into()),
            VolumeError::DeviceDisconnected("gone".into()),
            VolumeError::ConnectionTimeout("no answer".into()),
            VolumeError::io_of_class("odd", crate::os_error::OsErrorClass::Io),
        ];
        for error in others {
            assert!(!unreadable.goes_on_without(folder, &error), "{error:?}");
        }
        assert!(unreadable.met().is_empty());
        let no_rights = VolumeError::PermissionDenied {
            path: "/top/closed".into(),
            raw_os_error: None,
        };
        assert!(unreadable.goes_on_without(folder, &no_rights));
        assert_eq!(unreadable.met(), [folder.to_owned()]);
    }
}
