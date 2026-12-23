//! Why a listing accessor couldn't answer, as a leaf type.
//!
//! A module of its own because every engine area returns it (row accessors, the
//! tag sweep, compare, stats): any home with dependencies of its own welds its
//! callers into a cycle with them.

use crate::listing_id::ListingId;
use serde::{Deserialize, Serialize};

/// Why a listing accessor couldn't answer: gone, or a guarded row space changed.
///
/// Typed so the frontend can tell a pane whose listing went away (and re-list it)
/// from stale row indices, without reading a message. The cache lock recovers
/// from poison rather than refusing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type, thiserror::Error)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ListingLookupError {
    /// Ended by its pane, never started, or reclaimed by the orphan reaper.
    #[error("listing {listing_id} isn't cached")]
    Gone {
        /// The listing the caller asked for.
        listing_id: String,
    },
    /// The supplied row space is not the committed listing state.
    #[error("listing {listing_id} changed")]
    Changed {
        /// The listing whose rows changed.
        listing_id: String,
    },
    /// A re-sort that waited for the listing's tags was replaced by a newer re-sort of
    /// the same listing (Escape, or another sort pick), so it never ran.
    #[error("a newer re-sort of listing {listing_id} replaced this one")]
    Superseded {
        /// The listing the newer re-sort is for.
        listing_id: String,
    },
}

impl ListingLookupError {
    pub(crate) fn changed(listing_id: &ListingId) -> Self {
        Self::Changed {
            listing_id: listing_id.to_string(),
        }
    }

    pub(crate) fn superseded(listing_id: &ListingId) -> Self {
        Self::Superseded {
            listing_id: listing_id.to_string(),
        }
    }

    pub(crate) fn gone(listing_id: &ListingId) -> Self {
        Self::Gone {
            listing_id: listing_id.to_string(),
        }
    }
}
