//! Whether a place that went away and came back is still the one it was.
//!
//! A server can answer under the same address and name with something else behind it: a NAS that
//! serves an empty folder until its disks are up, or another box that took over the name. A
//! backend sees what's there, before and after; what counts as proof is the host's, which weighs
//! the same thing when it opens a share again itself.

use std::collections::HashMap;

/// What a place's top folder looked like. No `Debug`: the names are the person's.
// DEFAULT-OK: a look that found nothing proves nothing, so an operation waits.
#[derive(Clone, Default)]
pub struct PlaceLook {
    /// The GUID the server named itself with, `8-4-4-4-12` hex digits; all zeros when it has none.
    pub server_guid: String,
    /// The folder's own number on its file system.
    pub own: Option<u64>,
    /// The number behind each name in it, or the first of them in a long folder.
    pub entries: HashMap<String, u64>,
}

/// Judges two looks at one place.
///
/// ❗ An operation carries on into the place on a yes, and a move deletes originals on its word:
/// what can't be told is a no.
pub trait SamePlace: Send + Sync {
    /// Whether `now` is provably the place `was` was.
    fn is_the_same(&self, was: &PlaceLook, now: &PlaceLook) -> bool;
}

/// Nobody to judge, so nothing is ever proven.
pub(super) struct NothingProven;

impl SamePlace for NothingProven {
    fn is_the_same(&self, _was: &PlaceLook, _now: &PlaceLook) -> bool {
        false
    }
}
