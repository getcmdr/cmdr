//! Which size a row shows, under each of the three "Size display" settings: the
//! ONE copy of that rule. The frontend reads the answer per row
//! (`FileEntry.shownSize`, `DirStats.shownSize`) and per sum (`ListingStats`),
//! and only picks the field its setting names.

use serde::{Deserialize, Serialize};

/// What a row shows under each "Size display" setting (`listing.sizeDisplay`),
/// keyed by the setting's own values so the frontend picks one with
/// `shownSize[mode]` and decides nothing.
///
/// `None` means "no size to show" (the backend never learned one).
// DEFAULT-OK: all `None` is "no size known", which claims nothing about the disk.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ShownSizes {
    /// The content size.
    pub logical: Option<u64>,
    /// The on-disk size, or the content size when there's no on-disk one (every
    /// file on Windows, a network share's files): a visible size beats a blank.
    pub physical: Option<u64>,
    /// The smaller of the two, except that an on-disk size of 0 with content
    /// (a dataless iCloud or Dropbox placeholder) shows the content size: the
    /// file is that big, it just isn't here yet.
    pub smart: Option<u64>,
}

impl ShownSizes {
    /// The rule, from an entry's content size and its on-disk size.
    pub fn of(logical: Option<u64>, physical: Option<u64>) -> Self {
        let smart = match (logical, physical) {
            (Some(logical), Some(physical)) if physical > 0 => Some(logical.min(physical)),
            (Some(logical), _) => Some(logical),
            (None, physical) => physical,
        };
        Self {
            logical,
            physical: physical.or(logical),
            smart,
        }
    }
}

/// Sums of [`ShownSizes`] over many rows (a pane's total, its selection): each
/// field sums that setting's per-row value, so a sum always agrees with the rows
/// it covers, and a subset's sum never passes the whole's.
// DEFAULT-OK: zero is the true sum over no rows, where every tally starts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ShownSums {
    /// Sum of each row's [`ShownSizes::logical`].
    pub logical: u64,
    /// Sum of each row's [`ShownSizes::physical`].
    pub physical: u64,
    /// Sum of each row's [`ShownSizes::smart`].
    pub smart: u64,
}

impl ShownSums {
    /// Adds one row's sizes; a row with no size adds 0.
    pub fn add(&mut self, sizes: ShownSizes) {
        self.logical += sizes.logical.unwrap_or(0);
        self.physical += sizes.physical.unwrap_or(0);
        self.smart += sizes.smart.unwrap_or(0);
    }
}

#[cfg(test)]
#[path = "shown_size_test.rs"]
mod tests;
