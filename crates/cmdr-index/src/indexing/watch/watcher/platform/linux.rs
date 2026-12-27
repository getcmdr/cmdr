//! The `notify` backend, shared with the other OS that has no event journal.

pub(crate) use super::notify_backend::{SUPPORTS_EVENT_REPLAY, start, start_branches};

/// An inotify start fails on the watch budget, which a retry won't refill.
pub(crate) const A_FAILED_START_IS_A_LOST_WATCH: bool = false;

/// inotify watches each folder on its own, so what's written into a new one before its watch is up
/// has no event. Its "created" and "removed" are said once, when they happen.
pub(crate) const A_REMADE_FOLDER_HIDES_FILES: bool = true;
