//! Tauri commands for file system operations.

mod archive_writability;
mod attributes;
mod drag;
#[cfg(any(feature = "playwright-e2e", debug_assertions))]
mod e2e_support;
mod edited_destination;
mod extract;
mod git;
mod hidden_links_guard;
mod home_folder_guard;
mod listing;
mod move_rename_probe;
mod operations;
mod path_checks;
mod sfx_probe;
mod stat;
mod stored_spelling;
mod tag_editor;
mod unlock;
mod volume_copy;
mod write_ops;

pub use archive_writability::*;
pub use attributes::*;
pub use drag::*;
#[cfg(any(feature = "playwright-e2e", debug_assertions))]
pub use e2e_support::*;
pub use edited_destination::*;
pub use extract::*;
pub use git::*;
pub use hidden_links_guard::*;
pub use home_folder_guard::*;
pub use listing::*;
pub use move_rename_probe::*;
pub use operations::*;
pub use path_checks::*;
pub use sfx_probe::*;
pub use stat::*;
pub use stored_spelling::*;
pub use tag_editor::*;
pub use unlock::*;
pub use volume_copy::*;
pub use write_ops::*;

/// Expands a leading `~` to the user's home directory: the IPC edge's spelling of
/// `cmdr_fs::tilde::expand_tilde`, gated per command on the path being local.
pub(crate) use cmdr_fs::tilde::expand_tilde;
