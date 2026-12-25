//! The app's answer to the agent tools' `LiveListing` seam: the volume registry a pane's listing
//! resolves through (`VolumeManager`), so a live `list_dir` reads a folder the way a pane opens
//! it, archives included.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use cmdr_agent_tools::LiveListing;
use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::{ResolvedVolume, Volume};

use crate::volume_registry::get_volume_manager;

/// The app's own registry.
pub(super) struct AppLiveListing;

impl LiveListing for AppLiveListing {
    fn volume(&self, volume_id: &str) -> Option<Arc<dyn Volume>> {
        get_volume_manager().get(volume_id)
    }

    fn resolve_for_listing<'a>(
        &'a self,
        volume_id: &'a str,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = ResolvedVolume> + Send + 'a>> {
        Box::pin(get_volume_manager().resolve_to_list(volume_id, path))
    }
}
