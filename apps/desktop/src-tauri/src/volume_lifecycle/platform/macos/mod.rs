//! macOS: the `NSWorkspace` mount, unmount, and rename observer, and the DiskArbitration unmount
//! approver.

pub(crate) mod unmount_approver;
pub mod watcher;

#[cfg(test)]
mod rename_real_image;
#[cfg(test)]
mod share_back_live_test;

/// Nothing comes late: the mount table lists every share.
pub(crate) fn once_late_shares_are_known(_pass: impl FnOnce() + Send + 'static) {}

/// Every unmount has its own event, which takes the volume with it.
pub(crate) fn let_go_if_unmounted(_mount_path: &str) {}
