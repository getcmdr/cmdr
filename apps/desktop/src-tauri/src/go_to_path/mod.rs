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
pub mod complete;
pub mod history;

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathKind};
use cmdr_fs::typed_path::{TypedBy, TypedPath};
use cmdr_fs::typed_path_host::{AppHost, RESOLVE_DEADLINE};
use cmdr_fs::volume::{DEFAULT_VOLUME_ID, Volume};

use crate::about::place::{Mounts, NameLeads, name_leads};
use crate::volume_registry::get_volume_manager;

/// The contract the dialog branches on, shared with the browser demo's engine:
/// `cmdr_fs::go_to_path`, where the classification lives.
pub use cmdr_fs::go_to_path::GoToPathResolution;
/// What Tab answers, from the same place: `cmdr_fs::path_completion`.
pub use cmdr_fs::path_completion::{CompletionAsk, PathCompletion};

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
pub async fn resolve(input: &str, base_dir: &str, read_as: GoToText) -> GoToPathResolution {
    let host = registry();
    match read_as {
        GoToText::Path => resolve_over(input, base_dir, &host).await,
        GoToText::Name => resolve_name(input, base_dir, &host, Mounts::of_the_boot_disk).await,
        GoToText::Listed => resolve_listed(input, &host).await,
    }
}

/// What the dialog's text is, which decides how it's read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum GoToText {
    /// A typed or pasted path, read as a person means it.
    Path,
    /// Part of a folder's name, asked about with every letter. ❗ Looking it up wakes no drive
    /// but the one the pane is on, and lists no folder.
    Name,
    /// The app path of a row in the list: exactly that place, a space at its end included.
    Listed,
}

/// [`resolve_over`] for a name still being typed: what a link or a mount point leads to stays
/// unasked, so it's offered as a folder, and going there finds out.
async fn resolve_name(
    input: &str,
    base_dir: &str,
    host: &AppHost,
    boot_disk: impl FnOnce() -> Option<Mounts> + Send + 'static,
) -> GoToPathResolution {
    let base = pane_folder(base_dir);
    // ❗ A phone over MTP lists the whole folder to look one name up, for every letter. What the
    // pane shows is matched from memory (`by_name::folders_on_screen`).
    let lists_to_look = |base: &AppPathBuf| {
        base.kind() == PathKind::Scheme && host.volume(base).is_ok_and(|volume| volume.stat_lists_the_parent())
    };
    if base.as_ref().is_some_and(lists_to_look) {
        return GoToPathResolution::Invalid {
            reason: "looking it up would list the whole folder".into(),
        };
    }
    let name = input.trim();
    let asked = (base.as_ref().map(|base| base.wire().into_owned()), name.to_owned());
    let look = host.within(async move {
        let look = tokio::task::spawn_blocking(move || match asked {
            (Some(base), name) => boot_disk().map(|mounts| name_leads(&base, &name, &mounts)),
            (None, _) => Some(NameLeads::Near),
        });
        Ok(look.await.ok().flatten().unwrap_or(NameLeads::PastTheEdge))
    });
    match look.await {
        Ok(NameLeads::Near) => resolve_over(input, base_dir, host).await,
        Ok(NameLeads::Away) => match host.resolve_typed(name, base.as_deref(), TypedBy::Person).await {
            Ok(TypedPath { path, crossed_link }) => GoToPathResolution::Directory {
                path: path.wire().into_owned(),
                crossed_link,
            },
            Err(why) => GoToPathResolution::Invalid {
                reason: why.to_string(),
            },
        },
        Ok(NameLeads::PastTheEdge) | Err(_) => GoToPathResolution::Invalid {
            reason: "it leads past what can be asked about while someone types".into(),
        },
    }
}

async fn resolve_listed(path: &str, host: &AppHost) -> GoToPathResolution {
    match AppPathBuf::from_wire(path) {
        Ok(path) => {
            let listed = TypedPath {
                path,
                crossed_link: false,
            };
            cmdr_fs::go_to_path::answer(Ok(listed), host).await
        }
        Err(why) => GoToPathResolution::Invalid {
            reason: format!("not an app path: {why:?}"),
        },
    }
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
