//! "Go to path" backend, and the app's typed-path resolver.
//!
//! The dialog lets the user type a path (absolute, `~`-rooted, or relative to the
//! focused pane) and jump to it. All the path reasoning lives here so the frontend
//! stays a thin presenter (AGENTS.md principle 3, "smart backend, thin frontend").
//! The IPC wrappers in `commands/go_to_path.rs` are pass-throughs.
//!
//! [`AppHost::resolve_typed`] (`cmdr_fs::typed_path_host`) is the ONE resolver for text a person or an agent typed: Go to
//! path, the `cmdr` CLI's paths, deep links, and the MCP tools' path inputs
//! (`crates/cmdr-tools/src/agent_path.rs`). It
//! runs `cmdr_fs::typed_path` over [`AppHost`]: the volume registry picks the volume
//! holding a path and answers each `..` through `Volume::parent_for_dot_dot`, under a
//! timeout, so a hung mount refuses instead of blocking. Decisions: `DETAILS.md`.

pub mod by_name;
pub mod history;

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathKind};
use cmdr_fs::typed_path::TypedBy;
use cmdr_fs::typed_path_host::{AppHost, RESOLVE_DEADLINE};
use cmdr_fs::volume::{DEFAULT_VOLUME_ID, Volume};

use crate::volume_registry::get_volume_manager;

/// The contract the dialog branches on, shared with the browser demo's engine:
/// `cmdr_fs::go_to_path`, where the classification lives.
pub use cmdr_fs::go_to_path::GoToPathResolution;

/// The volume registry as the typed-path resolver asks it, with a fresh [`RESOLVE_DEADLINE`].
pub(crate) fn registry() -> AppHost {
    over(registry_volume_for, RESOLVE_DEADLINE)
}

/// Over `volume_for`, archives confirmed as the registry's routes confirm them.
fn over(volume_for: impl Fn(&AppPath) -> Option<Arc<dyn Volume>> + Send + Sync + 'static, budget: Duration) -> AppHost {
    let confirmer = get_volume_manager().archive_confirmer();
    AppHost::over(volume_for, budget).entering_archives(move |path| confirmer.confirm_on_disk(path).is_some())
}

/// The registered volume whose root holds `path`, the longest root winning (a mount
/// inside another), routed volumes (archives, `.git` portals) skipped: they route over
/// the disk that holds them. In memory, no syscall and no dial.
fn registry_volume_for(path: &AppPath) -> Option<Arc<dyn Volume>> {
    let manager = get_volume_manager();
    let held = manager
        .list_volumes_with_handles()
        .into_iter()
        .filter(|(_, volume)| !volume.routes_over_a_parent() && path.is_on_volume(volume.root()))
        .max_by_key(|(_, volume)| volume.root().wire().len())
        .map(|(_, volume)| volume);
    // A local path always has a disk: the boot volume, when no registered root is closer.
    held.or_else(|| {
        (path.kind() != PathKind::Scheme)
            .then(|| manager.get(DEFAULT_VOLUME_ID))
            .flatten()
    })
}

/// Resolves the dialog's `input` against `base_dir` (the focused pane's path, as the
/// frontend holds it) into a [`GoToPathResolution`]. A pane path that's no app path
/// reads a relative input as nothing to go to.
pub async fn resolve(input: &str, base_dir: &str) -> GoToPathResolution {
    resolve_over(input, base_dir, &registry()).await
}

/// The folder a pane's path names, `None` when it's no app path. A pane on its first start
/// stands on `~` as such.
fn pane_folder(base_dir: &str) -> Option<AppPathBuf> {
    AppPathBuf::from_wire(&cmdr_fs::tilde::expand_tilde(base_dir)).ok()
}

async fn resolve_over(input: &str, base_dir: &str, host: &AppHost) -> GoToPathResolution {
    let base = pane_folder(base_dir);
    let typed = host.resolve_typed(input.trim(), base.as_deref(), TypedBy::Person).await;
    cmdr_fs::go_to_path::answer(typed, host).await
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod wire_shape_tests;
