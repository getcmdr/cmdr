//! The app's answer to the crate's `VolumeFacts` seam: `location::facts::now`, the in-memory
//! snapshot every location tool resolves over.

use crate::tools::from_app::from_app;
use std::future::Future;
use std::pin::Pin;

use cmdr_agent_tools::VolumeFactsSource;
use cmdr_agent_tools::place::VolumeFacts;

/// The app's volume facts, read fresh on every call (they're in-memory and cheap).
pub(super) struct AppVolumeFacts;

impl VolumeFactsSource for AppVolumeFacts {
    fn now(&self) -> Pin<Box<dyn Future<Output = VolumeFacts> + Send + '_>> {
        Box::pin((from_app().volumes.facts)())
    }
}
