//! Picks this OS's reader for a Cloud Files item's state.

use super::PlaceholderState;
use std::path::Path;

#[cfg_attr(target_os = "windows", path = "windows.rs")]
#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(any(target_os = "linux", target_family = "wasm"), path = "none.rs")]
mod imp;

const _: fn(&Path) -> Option<PlaceholderState> = placeholder_state_at;
const _: fn(&Path) -> bool = is_online_only_at;

/// The state of the item at native `path` itself, read from its folder record without opening
/// it; `None` when unreadable or on an OS without Cloud Files.
pub(super) use imp::placeholder_state_at;

/// Whether the file at native `path` holds no local bytes (reading it downloads them), read off
/// metadata alone; `false` when unreadable or on an OS without cloud stubs.
pub(super) use imp::is_online_only_at;
