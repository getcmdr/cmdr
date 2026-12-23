//! Which OS's rules a grant's places follow here. A platform seam (`docs/guides/platform-seams.md`):
//! the rules themselves take an [`Os`] as a value (`../scope.rs`), so every OS's run in every OS's
//! tests.

use super::scope::Os;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

const _: fn() -> Os = this_os;

/// The OS Cmdr runs on.
pub(super) use imp::this_os;
