//! Whether an archive that isn't made yet would open: Compress asks before it packs one
//! (getcmdr/cmdr#2238). The answer is the reader's own pass over the names under the reader's own
//! limits, ❌ never a count of its own that could drift from it.

use super::error::ArchiveError;
use super::format::ArchiveFormat;
use super::index::{ArchiveIndex, build_index_within};
use super::raw::{RawEntry, TreeLimits};
use super::sidecars::SidecarLayout;

impl ArchiveIndex {
    /// The most items [`parse`](Self::parse) takes in one archive, folders the paths
    /// imply and the root included.
    pub const MAX_ITEMS: usize = TreeLimits::READER.nodes;

    /// The most bytes one archive's paths may add up to, its items' and their folders'.
    pub const MAX_PATH_BYTES: usize = TreeLimits::READER.path_bytes;

    /// The most memory a 7z's header may take to parse, as `sevenz-rust2` counts it.
    /// [`check_names`](Self::check_names) can't answer for it: it depends on more than
    /// names, so the 7z writer adds up its own header.
    pub const MAX_7Z_HEADER_BYTES: usize = super::sevenz::HEADER_MEMORY_LIMIT_KIB * 1024;

    /// Whether [`parse`](Self::parse) would take an archive of `format` holding `names`
    /// (each entry's name as the archive spells it, and whether it's a folder), so
    /// Compress can refuse one before packing it. `TooManyItems` or `PathsTooLong` when
    /// it wouldn't, from the same pass a parse makes, under `max_items` and
    /// `max_path_bytes`: [`MAX_ITEMS`](Self::MAX_ITEMS) and
    /// [`MAX_PATH_BYTES`](Self::MAX_PATH_BYTES) are a parse's own.
    pub fn check_names<'a>(
        names: impl IntoIterator<Item = (&'a str, bool)>,
        format: ArchiveFormat,
        max_items: usize,
        max_path_bytes: usize,
    ) -> Result<(), ArchiveError> {
        let limits = TreeLimits {
            nodes: max_items,
            path_bytes: max_path_bytes,
        };
        check_names_within(names, format, limits)
    }
}

/// What [`ArchiveIndex::check_names`] runs.
fn check_names_within<'a>(
    names: impl IntoIterator<Item = (&'a str, bool)>,
    format: ArchiveFormat,
    limits: TreeLimits,
) -> Result<(), ArchiveError> {
    let entries: Vec<(RawEntry, ())> = names
        .into_iter()
        .map(|(name, is_dir)| (RawEntry::named(name, is_dir), ()))
        .collect();
    let layout = match format {
        ArchiveFormat::Zip | ArchiveFormat::Ooxml => SidecarLayout::MacosxFolder,
        // Every other parser counts its entries on their own too, before the tree does.
        _ if entries.len() > limits.nodes => return Err(ArchiveError::TooManyItems { max: limits.nodes }),
        ArchiveFormat::Tar(_) => SidecarLayout::Siblings,
        _ => SidecarLayout::None,
    };
    build_index_within(entries, layout, limits).map(|_| ())
}

#[cfg(test)]
#[path = "fits_test.rs"]
mod tests;
