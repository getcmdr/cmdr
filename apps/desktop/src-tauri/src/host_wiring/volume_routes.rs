//! This app, answering what the volume registry's routes ask: the mirror of
//! `volume_registry/route_sources.rs`, which declares the questions.
//!
//! Every answer is looked up per call, so [`install`] needs no running app and `lib.rs`
//! can call it as `run()` starts.

use std::sync::Arc;

use cmdr_fs::volume::host::VolumeHost;
use cmdr_git::GitPortal;
use cmdr_restic::ResticRepos;

use crate::file_system::{git, restic, watcher};
use crate::volume_registry::RouteSources;

/// The app's answers, each from the part that keeps the thing asked for.
pub(crate) struct AppRouteSources;

impl RouteSources for AppRouteSources {
    fn volume_host(&self) -> VolumeHost {
        crate::volume_host::host()
    }

    fn git_portal_enabled(&self) -> bool {
        git::wiring::is_virtual_portal_enabled()
    }

    fn git_portal(&self) -> Arc<GitPortal> {
        Arc::clone(git::wiring::portal())
    }

    fn restic_repos(&self) -> Arc<ResticRepos> {
        Arc::clone(restic::wiring::repos())
    }

    fn panes_can_refresh(&self) -> bool {
        watcher::app_handle_present()
    }
}

/// Hands the answers to the registry. Call once, before anything can ask for a path.
pub fn install() {
    crate::volume_registry::install_route_sources(Box::new(AppRouteSources));
}
