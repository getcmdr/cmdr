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
    /// Whether the content and on-disk sizes differ enough to change a decision
    /// (compression, sparse files): see [`on_disk_differs`]. Drives the row's
    /// "sizes differ" warning and `cmdr://state`'s `(N on disk)` marker.
    pub on_disk_differs: bool,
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
            on_disk_differs: on_disk_differs(logical, physical),
        }
    }
}

/// Whether an entry's content and on-disk sizes differ enough to be worth a
/// second look: BOTH a ≥50% relative gap AND a ≥200 MB absolute one. A zero or
/// missing side is "unknown", ❌ never "empty": a dataless cloud placeholder
/// reads on-disk 0 with a real content size, and that's noise here.
pub fn on_disk_differs(logical: Option<u64>, physical: Option<u64>) -> bool {
    let (Some(logical), Some(physical)) = (logical, physical) else {
        return false;
    };
    if logical == 0 || physical == 0 {
        return false;
    }
    let diff = logical.abs_diff(physical);
    let smaller = logical.min(physical);
    // `diff * 2 >= smaller` rather than `diff >= smaller / 2`: integer division
    // would round the threshold down on odd byte counts.
    diff.saturating_mul(2) >= smaller && diff >= 200_000_000
}

/// The Rust side of a `shownSize` field: it holds nothing, because the value is
/// derived from the sizes the struct holds at the moment it's serialized (see
/// `entry/wire.rs`), so no writer of those sizes can leave it stale. The field
/// carries `#[specta(type = ShownSizes)]`, which keeps the wire type and the
/// struct's own field docs in `bindings.ts`. Deserializing ignores whatever the
/// wire held. In Rust, read the struct's `shown_sizes()`.
// DEFAULT-OK: it holds nothing, so there's no zero to claim anything.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShownOnWire;

/// Accepts the field present (any value, ignored) or absent, through
/// `deserialize_option`, which is how serde answers a missing field. That keeps
/// the field required in `bindings.ts`: a `#[serde(default)]` would mark it optional.
impl<'de> Deserialize<'de> for ShownOnWire {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Ignore;
        impl<'de> serde::de::Visitor<'de> for Ignore {
            type Value = ShownOnWire;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("anything, or nothing")
            }
            fn visit_none<E: serde::de::Error>(self) -> Result<ShownOnWire, E> {
                Ok(ShownOnWire)
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<ShownOnWire, E> {
                Ok(ShownOnWire)
            }
            fn visit_some<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<ShownOnWire, D::Error> {
                serde::de::IgnoredAny::deserialize(deserializer)?;
                Ok(ShownOnWire)
            }
        }
        deserializer.deserialize_option(Ignore)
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
