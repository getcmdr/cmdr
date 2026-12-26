//! What the routes ask the app around them, handed to the registry as it's made.
//!
//! The registry mints the volumes a path can lead into (an archive, a repo's `.git`
//! trees, a restic snapshot), and each reads through something the app parks elsewhere.
//! [`RouteSources`] is the list of those things, so this module names none of the ones
//! who keep them: the app's answers are `host_wiring/volume_routes.rs`.

use std::sync::Arc;

use cmdr_fs::volume::host::VolumeHost;
use cmdr_git::GitPortal;
use cmdr_restic::ResticRepos;

/// The app's side of the three routes. Every method is asked per call, ❌ never kept:
/// a person flips the portal switch while the app runs.
pub trait RouteSources: Send + Sync {
    /// The host a routed volume is built over, whose runtime also runs a remote confirm.
    fn volume_host(&self) -> VolumeHost;

    /// Whether the virtual `.git` trees are switched on. One atomic read: it's on every
    /// path-bearing call.
    fn git_portal_enabled(&self) -> bool;

    /// The one git portal. Asked only once a route is certain, since the first ask builds it.
    fn git_portal(&self) -> Arc<GitPortal>;

    /// The one restic hub, which holds every password and opened repo.
    fn restic_repos(&self) -> Arc<ResticRepos>;

    /// Whether panes exist that an archive's content watch could refresh. `false` in a
    /// headless test binary, so no test starts a real OS watch.
    fn panes_can_refresh(&self) -> bool;
}
