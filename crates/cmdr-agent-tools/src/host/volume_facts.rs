//! The `VolumeFacts` seam: every volume the host knows right now, for the resolver.

use std::future::Future;
use std::pin::Pin;

use crate::place::VolumeFacts;

/// What a host answers when a tool needs to place a location: an in-memory snapshot of
/// its volumes ([`VolumeFacts`]), taken at one instant.
///
/// ❌ Never a `statfs`, a mount table read, or a full volume listing: a tool resolves a
/// location before it does anything else, so this must answer fast whatever the network
/// is doing (the app's answer: `location/facts.rs`).
pub trait VolumeFactsSource: Send + Sync {
    /// The facts, now.
    fn now(&self) -> Pin<Box<dyn Future<Output = VolumeFacts> + Send + '_>>;
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::Host;
    use crate::test_support::TEST_RESULT_TOKENS;

    /// A host's facts: one mount area, no volumes.
    struct OneArea;

    impl VolumeFactsSource for OneArea {
        fn now(&self) -> Pin<Box<dyn Future<Output = VolumeFacts> + Send + '_>> {
            Box::pin(async {
                VolumeFacts {
                    volumes: Vec::new(),
                    mount_areas: vec!["/Volumes".to_string()],
                }
            })
        }
    }

    #[tokio::test]
    async fn a_host_answers_its_seams_facts_and_none_without_one() {
        let bare = Host::builder(tokio::runtime::Handle::current(), TEST_RESULT_TOKENS).build();
        assert!(bare.volume_facts().await.is_none(), "unavailable, ❌ never a panic");

        let host = Host::builder(tokio::runtime::Handle::current(), TEST_RESULT_TOKENS)
            .volume_facts(Arc::new(OneArea))
            .build();
        let facts = host.volume_facts().await.expect("the seam answers");
        assert_eq!(facts.mount_areas, ["/Volumes"]);
    }
}
