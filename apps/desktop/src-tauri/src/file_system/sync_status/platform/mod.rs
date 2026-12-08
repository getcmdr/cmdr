//! Picks this OS's probe: what one file's cloud state is.

use super::SyncKnowledge;
use std::path::Path;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

const _: fn(&Path) -> SyncKnowledge = sync_status_for;
const _: fn(&Path, &Path) -> Option<String> = provider_name;

/// What the OS knows about one native path's cloud state. May block for as long as
/// the owning provider takes (macOS's XPC), so it runs only on the service's pool.
pub(super) use imp::sync_status_for;

/// The display name of the cloud provider that owns native `path`, from the path's
/// shape alone (no syscall: a wedge report must not block), or `None`.
pub(super) use imp::provider_name;

/// The macOS probe with its File Provider domain resolver injected, for the bench.
#[cfg(all(test, target_os = "macos"))]
pub(super) use imp::knowledge_for;
