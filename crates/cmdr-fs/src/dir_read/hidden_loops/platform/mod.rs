//! Which mounts may list a link as the folder it points to, per OS.

use std::io;
use std::path::Path;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
#[cfg_attr(target_family = "wasm", path = "wasm.rs")]
mod imp;

#[cfg(unix)]
mod unix;

const _: fn(&Path) -> bool = may_hide_links;

/// Whether the mount holding a folder may list a link as a folder: anything but a known local
/// disk. A mount that won't say counts as one that may, since asking costs a stat per folder
/// and not asking can cost a walk that never ends.
pub(super) use imp::may_hide_links;

const _: fn(&Path) -> io::Result<bool> = asks_for_a_link;

/// Whether the mount gives away that a path is a link (`super::gives_away_a_link`), or the lost
/// connection that kept it from saying.
pub(super) use imp::asks_for_a_link;

const _: fn(&Path) -> bool = may_give_links_away;

/// Whether a folder's mount is of the kind that does (`super::may_give_links_away`).
pub(super) use imp::may_give_links_away;
