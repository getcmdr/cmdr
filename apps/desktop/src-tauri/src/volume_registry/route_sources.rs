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
/// answers. In the app a read before [`install`] is a bug, and it ends the app. ❌ Never
/// answer it: without the git and restic trees a path inside one counts as an ordinary
/// folder, which a write would then change, and no logger is up that early to say so.
pub(super) fn sources() -> &'static dyn RouteSources {
    SOURCES.get().map_or_else(uninstalled, Box::as_ref)
}

#[cfg(test)]
fn uninstalled() -> &'static dyn RouteSources {
    &crate::host_wiring::volume_routes::AppRouteSources
}

#[cfg(not(test))]
fn uninstalled() -> &'static dyn RouteSources {
    panic!("a path was routed before `lib.rs` wired the volume routes")
}

#[cfg(test)]
mod tests {
    use crate::test_support::place_in_lib_rs;

    /// A route asked before the sources are in ends the app, so `lib.rs` wires them ahead of
    /// everything but the F-key guard, which touches no path, and the panic hook.
    #[test]
    fn the_app_wires_the_routes_before_anything_can_ask_for_a_path() {
        let wired = place_in_lib_rs("host_wiring::volume_routes::install()");
        assert!(place_in_lib_rs("crash_reporter::install_panic_hook()") < wired);
        assert!(wired < place_in_lib_rs("cmdr_fs::open_file_limit::raise()"));
        assert!(wired < place_in_lib_rs("tauri_builder::configure("));
    }
}
