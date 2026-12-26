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
/// that has met no repo, and no panes, so no archive starts a content watch.
pub(super) struct TestRoutes {
    host: VolumeHost,
    /// The portal switch, for a cell that flips it as the setting does while the app runs.
    pub(super) git_portal_enabled: AtomicBool,
    git_portal: Arc<GitPortal>,
    restic_repos: Arc<ResticRepos>,
    /// Whether there are panes, for a cell that wants an archive's content watch.
    pub(super) panes_can_refresh: AtomicBool,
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
            panes_can_refresh: AtomicBool::new(false),
            _scratch: scratch,
        })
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
        self.panes_can_refresh.load(Ordering::Relaxed)
    }
}

/// A registry of a test's own, over routes of its own.
pub(crate) fn test_registry() -> VolumeManager {
    VolumeManager::new(TestRoutes::new())
}
