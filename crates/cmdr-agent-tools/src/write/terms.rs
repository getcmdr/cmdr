//! What a tool runs a transfer under (`transfer.rs`).

use cmdr_operations::CarriedProtected;

use super::transfer::MAX_SOURCES;

/// What a tool that names its sources itself (`extract_archive` lists an archive's entries) sets
/// beyond what a caller of `copy` can.
#[derive(Debug, Clone)]
pub(super) struct Terms {
    /// How many sources it may hold (a caller names at most [`MAX_SOURCES`]).
    pub(super) most_sources: usize,
    /// The most bytes the operation may read in all, counted on the streams as they are read.
    pub(super) byte_budget: Option<u64>,
    /// Each entry the tool judged at its landing where a folder meets an existing folder, so the
    /// question names exactly them and a yes covers exactly them, never the whole place. `None`
    /// for a tool that has no tree to walk: a merge is then a caution about the place.
    pub(super) landings: Option<Vec<CarriedProtected>>,
    /// The queue calls it an extract, ❌ not a copy.
    pub(super) is_extract: bool,
    /// Links at the top of the archive that no source stands for.
    pub(super) archive_links_left_out: u64,
}

impl Terms {
    /// What `copy` and `move` run under.
    pub(super) fn copy() -> Self {
        Self {
            most_sources: MAX_SOURCES,
            byte_budget: None,
            landings: None,
            is_extract: false,
            archive_links_left_out: 0,
        }
    }
}
