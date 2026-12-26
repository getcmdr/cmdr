//! What the routes read in this module's own tests: real parts, each a test's own.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::host::scratch::TempScratch;
use cmdr_git::GitPortal;
use cmdr_restic::ResticRepos;

use super::{RouteSources, VolumeManager};

/// The answers one test's registry gets: the portal switched on, a scripted git watcher, a hub
/// that has met no repo, and no panes, so no archive starts a real OS watch.
pub(super) struct TestRoutes {
    host: VolumeHost,
    git_portal_enabled: AtomicBool,
    git_portal: Arc<GitPortal>,
    restic_repos: Arc<ResticRepos>,
    /// Where an archive inside an archive unpacks.
    _scratch: TestDir,
}

/// The most the unpacked archives of one test may take.
const SCRATCH_BUDGET: u64 = 64 * 1024 * 1024;

impl TestRoutes {
    pub(super) fn new() -> Arc<Self> {
        let scratch = TestDir::new("volume-registry-scratch");
        let host = VolumeHost::builder()
            .scratch(Arc::new(TempScratch::new(scratch.to_path_buf(), SCRATCH_BUDGET)))
            .build();
        Arc::new(Self {
            git_portal_enabled: AtomicBool::new(true),
            git_portal: Arc::new(GitPortal::with_scripted_watcher(
                host.clone(),
                cmdr_git::no_git_state_sink(),
            )),
            restic_repos: Arc::new(ResticRepos::new(host.clone())),
            host,
            _scratch: scratch,
        })
    }

    /// Flips the portal switch, as the setting does while the app runs.
    /// The cell that does is a Unix one: its repo is a `LocalPosixVolume`.
    #[cfg(unix)]
    pub(super) fn set_git_portal_enabled(&self, enabled: bool) {
        self.git_portal_enabled.store(enabled, Ordering::Relaxed);
    }
}

impl RouteSources for TestRoutes {
    fn volume_host(&self) -> VolumeHost {
        self.host.clone()
    }

    fn git_portal_enabled(&self) -> bool {
        self.git_portal_enabled.load(Ordering::Relaxed)
    }

    fn git_portal(&self) -> Arc<GitPortal> {
        Arc::clone(&self.git_portal)
    }

    fn restic_repos(&self) -> Arc<ResticRepos> {
        Arc::clone(&self.restic_repos)
    }

    fn panes_can_refresh(&self) -> bool {
        false
    }
}

/// A registry of a test's own, over routes of its own.
pub(super) fn test_registry() -> VolumeManager {
    VolumeManager::new(TestRoutes::new())
}
