//! A live listing over a volume registry of its own, so a cell's paths take the routes a pane's do.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cmdr_agent_tools::LiveListing;
use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::{ResolvedVolume, Volume, VolumeId};

use crate::volume_registry::VolumeManager;

/// One volume in a registry of its own.
pub(super) struct RegistryVolumes {
    manager: VolumeManager,
    /// Whether anything asked for a route.
    pub(super) routed: Arc<AtomicBool>,
}

impl RegistryVolumes {
    pub(super) fn of(volume_id: &str, volume: Arc<dyn Volume>) -> Self {
        let manager = crate::volume_registry::test_support::own_registry();
        manager.register(&cmdr_fs::testing::test_volume_id(volume_id), volume);
        Self {
            manager,
            routed: Arc::default(),
        }
    }
}

impl LiveListing for RegistryVolumes {
    fn volume(&self, volume_id: &VolumeId) -> Option<Arc<dyn Volume>> {
        self.manager.get(volume_id)
    }

    fn resolve_for_listing<'a>(
        &'a self,
        volume_id: &'a VolumeId,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = ResolvedVolume> + Send + 'a>> {
        self.routed.store(true, Ordering::SeqCst);
        Box::pin(self.manager.resolve_to_list(volume_id.as_str(), path))
    }
}
