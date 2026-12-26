//! The app's answer to the agent tools' `LiveListing` seam: the volume registry a pane's listing
//! resolves through (`VolumeManager`), so a live `list_dir` reads a folder the way a pane opens
//! it, archives included.

use crate::tools::from_app::from_app;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use cmdr_agent_tools::LiveListing;
use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::{ResolvedVolume, Volume};

/// The app's own registry.
pub(super) struct AppLiveListing;

impl LiveListing for AppLiveListing {
    fn volume(&self, volume_id: &str) -> Option<Arc<dyn Volume>> {
        (from_app().volumes.get)(volume_id)
    }

    fn resolve_for_listing<'a>(
        &'a self,
        volume_id: &'a str,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = ResolvedVolume> + Send + 'a>> {
        Box::pin((from_app().volumes.resolve_to_list)(volume_id, path))
    }
}
