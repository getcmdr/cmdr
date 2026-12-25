//! macOS: the `NSWorkspace` mount, unmount, and rename observer, and the DiskArbitration unmount
//! approver.

pub(crate) mod unmount_approver;
pub mod watcher;

#[cfg(test)]
mod rename_real_image;
