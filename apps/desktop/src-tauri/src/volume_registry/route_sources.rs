//! What the routes ask the app around them, handed in at launch.
//!
//! The registry mints the volumes a path can lead into (an archive, a repo's `.git`
//! trees, a restic snapshot), and each reads through something the app parks elsewhere.
//! [`RouteSources`] is the list of those things, so this module names none of the ones
//! who keep them: the app's answers are `host_wiring/volume_routes.rs`, and `lib.rs`
//! installs them before anything can ask for a path.

use std::sync::{Arc, OnceLock};

use cmdr_fs::volume::host::VolumeHost;
use cmdr_git::GitPortal;
use cmdr_restic::ResticRepos;

/// The app's side of the three routes. Every method is asked per call, ❌ never kept:
/// a person flips the portal switch while the app runs.
pub(crate) trait RouteSources: Send + Sync {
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

/// The sources [`install`] was handed.
static SOURCES: OnceLock<Box<dyn RouteSources>> = OnceLock::new();

/// Keeps the sources `host_wiring::volume_routes::install` built, the only caller.
pub(crate) fn install(sources: Box<dyn RouteSources>) {
    if SOURCES.set(sources).is_err() {
        log::warn!(target: "volume", "the volume routes were already wired; keeping the first sources");
    }
}

/// Who answers the routes. In a test binary, where nothing installs, the app's real
/// answers; in the app a read before [`install`] is a bug, so it's loud, and that path
/// gets no `.git` trees and a hub of its own.
pub(super) fn sources() -> &'static dyn RouteSources {
    SOURCES.get().map_or_else(uninstalled, Box::as_ref)
}

#[cfg(test)]
fn uninstalled() -> &'static dyn RouteSources {
    &crate::host_wiring::volume_routes::AppRouteSources
}

#[cfg(not(test))]
fn uninstalled() -> &'static dyn RouteSources {
    crate::log_error!(target: "volume", "a path was routed before the volume routes were wired; answering detached");
    &Detached
}

/// The answers of an app that never wired its own.
#[cfg(not(test))]
struct Detached;

#[cfg(not(test))]
impl RouteSources for Detached {
    fn volume_host(&self) -> VolumeHost {
        VolumeHost::detached()
    }

    fn git_portal_enabled(&self) -> bool {
        false
    }

    fn git_portal(&self) -> Arc<GitPortal> {
        Arc::new(GitPortal::new(VolumeHost::detached(), cmdr_git::no_git_state_sink()))
    }

    fn restic_repos(&self) -> Arc<ResticRepos> {
        Arc::new(ResticRepos::new(VolumeHost::detached()))
    }

    fn panes_can_refresh(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use crate::test_support::place_in_lib_rs;

    /// A route asked before the sources are in answers detached, so `lib.rs` wires them
    /// before it builds the app, whose windows and plugins can already ask for a path.
    #[test]
    fn the_app_wires_the_routes_before_anything_can_ask_for_a_path() {
        let wired = place_in_lib_rs("host_wiring::volume_routes::install()");
        assert!(wired < place_in_lib_rs("tauri_builder::configure("));
    }
}
