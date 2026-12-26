//! Linux: the two mount watchers, one on the mount table and one on GVFS's shares, which never reach
//! it.

mod gvfs_watcher;
pub(crate) mod watcher;

pub(crate) use gvfs_watcher::{let_go_if_unmounted, once_late_shares_are_known};
