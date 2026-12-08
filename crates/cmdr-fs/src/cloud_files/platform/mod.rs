//! Picks this OS's reader for a Cloud Files item's state.

use super::PlaceholderState;
use std::path::Path;

#[cfg_attr(target_os = "windows", path = "windows.rs")]
#[cfg_attr(
    any(target_os = "macos", target_os = "linux", target_family = "wasm"),
    path = "none.rs"
)]
mod imp;

const _: fn(&Path) -> Option<PlaceholderState> = placeholder_state_at;

/// The state of the item at native `path` itself, read from its folder record without opening
/// it; `None` when unreadable or on an OS without Cloud Files.
pub(super) use imp::placeholder_state_at;
