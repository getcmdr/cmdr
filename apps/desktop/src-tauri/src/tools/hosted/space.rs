//! The app's answer to the agent tools' `Space` seam: the space poller's cached readings, which
//! cover whatever something watches (the boot volume always, plus the volumes the panes show).

use crate::tools::from_app::from_app;
use cmdr_agent_tools::Space;
use cmdr_fs::volume::SpaceInfo;

/// The poller's cache.
pub(super) struct AppSpace;

impl Space for AppSpace {
    fn space(&self, volume_id: &str) -> Option<SpaceInfo> {
        (from_app().volumes.cached_space)(volume_id)
    }
}
