//! How long a listing may speak for the files it named, where a delete goes by its word: a phone has
//! no stat of one file, so asking about each would list its folder each time.

use std::time::Duration;

use crate::rt::time::{Instant, now};

/// How old a folder's listing may be when a file's turn comes. One that takes long to read is read
/// again less often ([`ListingAge::is_stale`]), so re-reading never dominates the delete.
pub(crate) const LISTING_STAYS_FRESH: Duration = Duration::from_secs(5);

/// How old one listing is.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ListingAge {
    asked_at: Instant,
    took: Duration,
}

impl ListingAge {
    /// Call it right before the listing: that's how old its rows can be.
    pub(crate) fn asking_now() -> Self {
        Self {
            asked_at: now(),
            took: Duration::ZERO,
        }
    }

    /// The same listing, now that it answered.
    #[must_use]
    pub(crate) fn answered(self) -> Self {
        Self {
            took: now().duration_since(self.asked_at),
            ..self
        }
    }

    pub(crate) fn is_stale(&self) -> bool {
        now().duration_since(self.asked_at) > LISTING_STAYS_FRESH.max(self.took * 10)
    }
}
