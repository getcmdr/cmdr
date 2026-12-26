//! The one way visits reach the scorer: counts, handed in by the host.
//!
//! Which folders a person opened is their data, and an index is a cache, so the files
//! belong to a store outside this crate (`cmdr-visits`). This crate can ask how often
//! each folder was opened and nothing else: ❌ no recording, no path, no delete here.

use std::collections::HashMap;

use cmdr_fs::volume::VolumeId;

/// How often each folder was opened, for a scoring pass to read.
pub trait VisitCounts: Send + Sync {
    /// Visit counts for `volume_id`, keyed by the folder's index path. Empty when there
    /// are none, or none can be read: the signal is absent, not wrong. Called once per
    /// pass, on a blocking thread.
    fn counts(&self, volume_id: &VolumeId) -> HashMap<String, u32>;

    /// Block until the store has let go of any file an older build kept in the index's
    /// place. In a host with one folder for everything, that build's combined store sits
    /// where the weights go, so nothing here may open the weights before this returns.
    fn wait_until_settled(&self);
}

/// A host with no visits, for a test that isn't about them.
#[cfg(test)]
pub(crate) struct NoVisits;

#[cfg(test)]
impl VisitCounts for NoVisits {
    fn counts(&self, _volume_id: &VolumeId) -> HashMap<String, u32> {
        HashMap::new()
    }

    fn wait_until_settled(&self) {}
}
