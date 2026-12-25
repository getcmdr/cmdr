//! Which Finder tags a listing's rows carry, and on how many: what "Filter by tag…" lists and what
//! a typed `tag:` is checked against. The quick filter doesn't count here, so a pick never
//! takes the other tags off the list.

use std::collections::HashMap;
use std::sync::Arc;

use cmdr_fs::finder_tags::tag_key;
use cmdr_fs::ignore_poison::RwLockIgnorePoison;
use serde::{Deserialize, Serialize};

use crate::cached_listing::CachedListing;
use crate::fact_sweep::TagsState;
use crate::listing_id::ListingId;
use crate::sorting::TagReads;
use crate::{Inner, ListingLookupError};

/// One tag on a listing's rows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ListingTag {
    /// The name as most of the rows spell it.
    pub name: String,
    /// Finder's color index, as most of the rows have it (`TagRef::color`).
    pub color: u8,
    /// How many rows carry it, in any spelling.
    pub count: usize,
}

/// One tag's rows while counting.
#[derive(Default)]
struct Tally<'a> {
    rows: usize,
    spellings: HashMap<(&'a str, u8), usize>,
}

/// The tags on the rows a pane with this `include_hidden` could show, by name key.
fn count_tags(listing: &CachedListing, include_hidden: bool) -> Vec<ListingTag> {
    let mut tallies: HashMap<String, Tally<'_>> = HashMap::new();
    for entry in listing.entries().iter().filter(|entry| !entry.tags.is_empty()) {
        if !listing.shows_with_filter(entry, include_hidden, None) {
            continue;
        }
        let mut on_row: Vec<String> = Vec::with_capacity(entry.tags.len());
        for tag in &entry.tags {
            let key = tag_key(&tag.name).into_owned();
            if on_row.contains(&key) {
                continue;
            }
            let tally = tallies.entry(key.clone()).or_default();
            tally.rows += 1;
            *tally.spellings.entry((&tag.name, tag.color)).or_default() += 1;
            on_row.push(key);
        }
    }
    let mut tags: Vec<(String, ListingTag)> = tallies
        .into_iter()
        .filter_map(|(key, tally)| {
            // The name breaks a tie, so the answer never depends on the rows' order.
            let ((name, color), _) = tally
                .spellings
                .into_iter()
                .max_by(|(a, a_rows), (b, b_rows)| a_rows.cmp(b_rows).then_with(|| b.cmp(a)))?;
            let tag = ListingTag {
                name: name.to_string(),
                color,
                count: tally.rows,
            };
            Some((key, tag))
        })
        .collect();
    tags.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
    tags.into_iter().map(|(_, tag)| tag).collect()
}

/// Counts one waiting read in `TagSweepState::readers`, so the sweep reports its progress, and
/// takes it out again however the wait ends, a dropped call included.
struct Waiting<'a> {
    engine: &'a Inner,
    listing_id: &'a ListingId,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        let mut cache = self.engine.write_cache();
        if let Some((listing, _publish)) = cache.get_mut(self.listing_id) {
            listing.tag_sweep.readers = listing.tag_sweep.readers.saturating_sub(1);
        }
    }
}

impl Inner {
    /// [`super::Listings::tags`]. Like `hold_for_tags`, but it wants no tags itself and leaves the
    /// re-sorts' `resort_epoch` alone, so neither calls the other off.
    pub(crate) async fn get_listing_tags(
        self: &Arc<Self>,
        listing_id: &ListingId,
        include_hidden: bool,
    ) -> Result<Vec<ListingTag>, ListingLookupError> {
        let mut changes = {
            let mut cache = self.write_cache();
            let (listing, _publish) = cache
                .get_mut(listing_id)
                .ok_or_else(|| ListingLookupError::gone(listing_id))?;
            listing.touch();
            listing.tag_sweep.readers += 1;
            listing.tag_sweep.subscribe()
        };
        let _waiting = Waiting {
            engine: self,
            listing_id,
        };
        loop {
            {
                let cache = self.cache.read_ignore_poison();
                let listing = cache
                    .get(listing_id)
                    .ok_or_else(|| ListingLookupError::gone(listing_id))?;
                match (listing.tag_reads(), listing.tag_sweep.state) {
                    // Nothing to read, so what the rows hold is all there is.
                    (TagReads::Unreadable, _) | (_, TagsState::Settled) => {
                        return Ok(count_tags(listing, include_hidden));
                    }
                    (_, TagsState::NotWanted) => return Err(ListingLookupError::superseded(listing_id)),
                    (_, TagsState::Sweeping { .. }) => {}
                }
            }
            if changes.changed().await.is_err() {
                return Err(ListingLookupError::gone(listing_id));
            }
        }
    }
}
