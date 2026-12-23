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
        names: impl IntoIterator<Item = (&'a str, bool), IntoIter: Clone>,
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

    /// How many bytes the names of a zip's `__MACOSX` entries may add up to beside `names`, for
    /// [`parse`](Self::parse) to still take it under `max_path_bytes`: a parse counts every
    /// entry's name against one budget, the hidden ones' too. Those are no items and no paths of
    /// the tree, so [`check_names`](Self::check_names) answers for the rest.
    pub fn room_for_sidecar_names<'a>(names: impl IntoIterator<Item = &'a str>, max_path_bytes: usize) -> usize {
        max_path_bytes.saturating_sub(names.into_iter().map(str::len).sum())
    }
}

/// What [`ArchiveIndex::check_names`] runs.
fn check_names_within<'a>(
    names: impl IntoIterator<Item = (&'a str, bool), IntoIter: Clone>,
    format: ArchiveFormat,
    limits: TreeLimits,
) -> Result<(), ArchiveError> {
    let names = names.into_iter();
    if surely_fits(names.clone(), limits) {
        return Ok(());
    }
    let entries: Vec<(RawEntry, ())> = names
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

/// Whether `names` fit `limits` by a count that's never under the tree's: one pass, nothing
/// allocated. The tree a check builds costs seconds and a gigabyte near the limits, and an
/// ordinary compress is far from them.
///
/// It counts each name's leading paths that the name before it doesn't share, so every path
/// in the tree is counted the first time a name brings it, and again only when the names come
/// back to a folder they left. ❗ A `false` says nothing: it's the reader's own pass that
/// refuses, ❌ never this count.
fn surely_fits<'a>(names: impl IntoIterator<Item = (&'a str, bool)>, limits: TreeLimits) -> bool {
    let is_separator = |byte: &u8| matches!(byte, b'/' | b'\\');
    // The root is a node, with an empty path. An entry's own name counts too, whole, against
    // the same budget.
    let (mut entries, mut nodes, mut path_bytes, mut name_bytes) = (0usize, 1usize, 0usize, 0usize);
    let mut before: &[u8] = b"";
    for (name, _) in names {
        let name = name.as_bytes();
        let shared = name
            .iter()
            .zip(before)
            .take_while(|(ours, theirs)| ours == theirs)
            .count();
        entries += 1;
        name_bytes += name.len();
        for end in 1..=name.len() {
            // A path ends before a separator, or with the name.
            let ends_here = name.get(end).is_none_or(is_separator) && !is_separator(&name[end - 1]);
            // Theirs too, when it's as long as this and ends in the same place.
            let theirs = end <= shared && before.get(end).is_none_or(is_separator);
            if ends_here && !theirs {
                nodes += 1;
                path_bytes += end;
            }
        }
        before = name;
        if entries.max(nodes) > limits.nodes || name_bytes.max(path_bytes) > limits.path_bytes {
            return false;
        }
    }
    true
}

#[cfg(test)]
#[path = "fits_test.rs"]
mod tests;
