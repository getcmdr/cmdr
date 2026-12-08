//! Picks this OS's two halves of the online-only routing predicate: where an item
//! sits, and whether its own metadata marks it online-only.

use std::fs::Metadata;
use std::path::Path;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
#[cfg_attr(any(target_os = "linux", target_family = "wasm"), path = "none.rs")]
mod imp;

const _: fn(&Path, &Path) -> bool = is_inside_known_cloud_drive;
const _: fn(&Metadata) -> bool = metadata_is_online_only;

/// Whether symlink-resolved `path` sits inside a cloud drive whose provider keeps
/// what's deleted recoverable, and isn't the drive's own root.
///
/// HALF the routing predicate: being here makes an item's online-only mark
/// meaningful, and ❌ never routes anything on its own. `home` is injected so the
/// macOS rule is testable without a real cloud folder.
pub(crate) use imp::is_inside_known_cloud_drive;

/// Whether metadata the caller already has marks the item online-only.
///
/// Takes `std::fs::Metadata` rather than a path so a walk that just stat'ed an
/// entry pays nothing extra to ask. It must be `symlink_metadata`: see
/// `is_online_only`. ❗ A wrong "yes" routes a recoverable trash to a permanent
/// delete, so every arm answers "no" when it can't tell.
pub(crate) use imp::metadata_is_online_only;
