//! The app's one volume registry, `get_volume_manager()`, and what its routes read.
//!
//! The registry itself names no part of the app. Everyone else reaches it here, so this
//! file names nobody but the registry: the answers its routes need come in through
//! [`install_route_sources`], from `host_wiring/volume_routes.rs`.

use std::sync::{Arc, LazyLock, OnceLock};

use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::FolderRoutes;

#[cfg(target_os = "macos")]
pub(crate) use cmdr_volumes::RootMove;
pub(crate) use cmdr_volumes::{
    ArchiveWritability, ArrivalOnReconnect, RootRemoval, RootReplacement, RouteSources, SfxProbeVerdict,
    StaleRootOutcome, VolumeManager, connection_news, is_stale_mount, volume_holds_real_repos,
};

/// The sources [`install_route_sources`] was handed.
static SOURCES: OnceLock<Arc<dyn RouteSources>> = OnceLock::new();

/// The process-wide volume registry, created on first access.
static VOLUME_MANAGER: LazyLock<VolumeManager> = LazyLock::new(|| VolumeManager::new(Arc::clone(sources())));

/// Returns a reference to the global volume manager.
///
/// Which volumes get registered at startup is `file_system`'s job
/// (`init_volume_manager`).
pub(crate) fn get_volume_manager() -> &'static VolumeManager {
    &VOLUME_MANAGER
}

/// Keeps the sources `host_wiring::volume_routes::install` built, the only caller.
pub(crate) fn install_route_sources(sources: Arc<dyn RouteSources>) {
    if SOURCES.set(sources).is_err() {
        log::warn!(target: "volume", "the volume routes were already wired; keeping the first sources");
    }
}

/// Who answers the routes. In a test binary, where nothing installs, the app's real
/// answers. In the app a read before [`install_route_sources`] is a bug, and it ends the app.
/// ❌ Never answer it: without the git and restic trees a path inside one counts as an
/// ordinary folder, which a write would then change, and no logger is up that early to say so.
fn sources() -> &'static Arc<dyn RouteSources> {
    SOURCES.get_or_init(uninstalled)
}

#[cfg(test)]
fn uninstalled() -> Arc<dyn RouteSources> {
    Arc::new(crate::host_wiring::volume_routes::AppRouteSources)
}

#[cfg(not(test))]
fn uninstalled() -> Arc<dyn RouteSources> {
    panic!("the volume registry was used before `lib.rs` wired the volume routes")
}

/// Whether a route, rather than the volume that physically holds it, could serve `path`, by the
/// git portal switch right now: [`the registry's`](cmdr_volumes::app_path_routes_over_its_parent).
pub fn app_path_routes_over_its_parent(path: &AppPath) -> bool {
    cmdr_volumes::app_path_routes_over_its_parent(path, sources().git_portal_enabled())
}

/// The same for every path right in `folder`: [`the registry's`](cmdr_volumes::app_path_routes_in_folder).
pub(crate) fn app_path_routes_in_folder(folder: &AppPath) -> FolderRoutes {
    cmdr_volumes::app_path_routes_in_folder(folder, sources().git_portal_enabled())
}

/// Test isolation for the process-global `VolumeManager`.
#[cfg(test)]
pub(crate) mod test_support {
    use std::sync::Arc;

    use cmdr_fs::testing::test_volume_id;
    use cmdr_fs::volume::{Volume, VolumeId};

    use super::{VolumeManager, get_volume_manager, sources};
    pub(crate) use cmdr_volumes::testing::{RetiringVolume, root_on_any_host};

    /// A registry of a test's own, its routes reading what the app's do.
    pub(crate) fn own_registry() -> VolumeManager {
        VolumeManager::new(Arc::clone(sources()))
    }

    /// A registration in the process-global `VolumeManager`, reverted on drop.
    ///
    /// **Why this exists.** Under plain `cargo test` a crate's tests share one
    /// process, so `get_volume_manager()` is shared by every test at once. A test
    /// that registers a WELL-KNOWN id (`"root"` above all) replaces what the tests
    /// beside it depend on: `create_*_core(None, …)` and `write_payload_to_dir(None, …)`
    /// resolve `None` to `"root"` and expect a real local-FS volume there, so a
    /// leftover `InMemoryVolume` under that id turns their real-FS assertions red
    /// with no hint of who swapped it. A bare `unregister` in the teardown can't
    /// put back what was there before, and it never runs at all when an assertion
    /// fails first. Restoring the previous value from `Drop` (which runs on unwind
    /// too) keeps the swap scoped to the test that made it.
    ///
    /// A test that can pick a UNIQUE volume id should do that instead; this is for
    /// the few that have to exercise a hardcoded one. Mirrors
    /// `listing::testing::TestListingGuard` (over the listing cache).
    ///
    /// Keep the guard on the stack (`let _root = …`, never `let _ = …`): a `_`
    /// binding drops immediately and the registration is gone before the test runs.
    pub(crate) struct TestVolumeRegistration {
        volume_id: VolumeId,
        previous: Option<Arc<dyn Volume>>,
    }

    impl TestVolumeRegistration {
        /// Registers `volume` under `volume_id`, remembering whatever was there.
        ///
        /// `force_register`, because swapping in a volume with a DIFFERENT root is
        /// the whole point of the guard, and `register` keeps the incumbent there.
        pub(crate) fn install(volume_id: &str, volume: Arc<dyn Volume>) -> Self {
            let manager = get_volume_manager();
            let volume_id = test_volume_id(volume_id);
            let previous = manager.get(&volume_id);
            manager.force_register(&volume_id, volume);
            Self { volume_id, previous }
        }
    }

    impl Drop for TestVolumeRegistration {
        fn drop(&mut self) {
            let manager = get_volume_manager();
            match self.previous.take() {
                // `force_register`, not `register`: putting the previous value back
                // has to be unconditional, and `register` keeps the incumbent when
                // the two volumes have different roots.
                Some(previous) => manager.force_register(&self.volume_id, previous),
                None => manager.unregister(&self.volume_id),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_support::place_in_lib_rs;

    /// The registry used before the sources are in ends the app, so `lib.rs` wires them ahead of
    /// everything but the F-key guard, which touches no path, and the panic hook.
    #[test]
    fn the_app_wires_the_routes_before_anything_can_ask_for_a_path() {
        let wired = place_in_lib_rs("host_wiring::volume_routes::install()");
        assert!(place_in_lib_rs("crash_reporter::install_panic_hook()") < wired);
        assert!(wired < place_in_lib_rs("cmdr_fs::open_file_limit::raise()"));
        assert!(wired < place_in_lib_rs("tauri_builder::configure("));
    }
}
