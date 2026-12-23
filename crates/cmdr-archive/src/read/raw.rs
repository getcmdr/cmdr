//! The parser contract: what every format's `parse` (in [`super::zip`] /
//! [`super::tar`] / [`super::sevenz`]) hands the shared tree builder in
//! [`super::index`], and the entry-count and path-byte caps a forward-scanning
//! parser enforces before the tree ever sees its output. The parsers and the
//! index both build on it, and it builds on neither.

use cmdr_fs::metadata::Xattr;

use super::error::ArchiveError;
use super::link_target::LinkTarget;
use super::name::MAX_ENTRY_PATH_BYTES;

/// Maximum number of nodes (files plus synthesized directories) in one archive's
/// tree. The backstop against the many-entries axis of memory amplification: the
/// per-entry `MAX_COMPONENT_DEPTH` cap (in `name.rs`) bounds each entry's cost,
/// but a central directory with a huge number of deep-ish
/// entries could still sum to an oversized tree from a modest input. Exceeding
/// this fails the whole parse (`TooManyItems`) rather than risking an OOM.
///
/// 2,000,000 is well beyond real archives (the Linux kernel source is ~90k
/// files, a Chromium checkout ~400k), so a legitimate archive never trips it; it
/// only fires on a hostile blow-up. It bounds node *count*; what the nodes' paths
/// take is [`MAX_PATH_BYTES`]'s to bound.
pub(super) const MAX_TREE_NODES: usize = 2_000_000;

/// The most bytes of paths one archive may hold: its entries' names as a parser
/// collects them, and separately its tree's paths, where every folder on the way
/// to an entry has one of its own. Past it the parse fails `PathsTooLong`, like
/// [`MAX_TREE_NODES`]. No format bounds this itself: a tar's or 7z's names are
/// compressed, and even a zip's 64 KB names multiply by the folders in them.
///
/// 256 MiB is 134 bytes for each of the 2,000,000 nodes that cap allows, so an
/// archive of ordinary paths meets that one first (a Chromium checkout's paths
/// sum to some 30 MB).
pub(super) const MAX_PATH_BYTES: usize = 256 * 1024 * 1024;

/// What one archive's tree may take: the reader's own limits, or a test's smaller ones.
#[derive(Debug, Clone, Copy)]
pub(super) struct TreeLimits {
    /// Nodes, folders the paths imply and the root included.
    pub(super) nodes: usize,
    /// Path bytes, for the entries' names and for the tree's paths each.
    pub(super) path_bytes: usize,
}

impl TreeLimits {
    /// What every read holds an archive to.
    pub(super) const READER: Self = Self {
        nodes: MAX_TREE_NODES,
        path_bytes: MAX_PATH_BYTES,
    };
}

/// Counts path bytes against [`MAX_PATH_BYTES`].
pub(super) struct PathBudget {
    max: usize,
    used: usize,
}

impl PathBudget {
    /// A budget of `max` bytes: [`MAX_PATH_BYTES`], or a test's smaller one.
    pub(super) fn new(max: usize) -> Self {
        Self { max, used: 0 }
    }

    /// Takes `bytes`, or `PathsTooLong` once more than the budget is taken.
    pub(super) fn take(&mut self, bytes: usize) -> Result<(), ArchiveError> {
        self.used = self.used.saturating_add(bytes);
        if self.used > self.max {
            return Err(ArchiveError::PathsTooLong { max: self.max });
        }
        Ok(())
    }
}

/// The most xattr bytes (names plus values) one archive may hold: a tar's
/// `SCHILY.xattr.*` pax records and its `._name` sidecars, which a forward scan
/// can only read as it passes them, and which then live as long as the cached
/// index. Past it the rest is dropped and logged, and those items land without
/// their xattrs. Real archives hold kilobytes (a Finder tag is ~50 bytes).
const MAX_HELD_XATTR_BYTES: usize = 32 * 1024 * 1024;

/// The most xattrs one archive may hold, dropped past it like
/// [`MAX_HELD_XATTR_BYTES`]. An xattr takes some 80 bytes besides its name and
/// value, so a great many tiny ones would cost far more than those bytes say. A
/// Linux backup carries one or two for each file (`security.selinux`), so an
/// ordinary one meets the byte limit first.
const MAX_HELD_XATTRS: usize = 1_000_000;

/// Counts a scan's xattrs against the two limits, before they're copied out.
pub(super) struct XattrBudget {
    bytes_left: usize,
    count_left: usize,
    dropped: usize,
}

impl XattrBudget {
    /// The budget for one archive.
    pub(super) fn for_archive() -> Self {
        Self::new(MAX_HELD_XATTR_BYTES, MAX_HELD_XATTRS)
    }

    fn new(bytes_left: usize, count_left: usize) -> Self {
        Self {
            bytes_left,
            count_left,
            dropped: 0,
        }
    }

    /// Takes the room for one xattr with a name and a value this long, or
    /// answers `false`: it's to be dropped. A smaller one after it may still fit.
    pub(super) fn take(&mut self, name_len: usize, value_len: usize) -> bool {
        let size = name_len.saturating_add(value_len);
        if self.count_left == 0 || size > self.bytes_left {
            self.dropped += 1;
            return false;
        }
        self.count_left -= 1;
        self.bytes_left -= size;
        true
    }

    /// The ones of `xattrs` that fit. The room the dropped ones took goes too, or
    /// a list emptied here would still hold its slots.
    pub(super) fn keep(&mut self, mut xattrs: Vec<Xattr>) -> Vec<Xattr> {
        xattrs.retain(|xattr| self.take(xattr.name.len(), xattr.value.len()));
        xattrs.shrink_to_fit();
        xattrs
    }

    /// Logs how many were dropped, if any.
    pub(super) fn log_dropped(&self) {
        if self.dropped > 0 {
            log::warn!(
                target: "archive",
                "Dropped xattrs past the archive's limits ({MAX_HELD_XATTR_BYTES} B, {MAX_HELD_XATTRS} in all): {}. \
                 Their items land without them",
                self.dropped
            );
        }
    }
}

/// `name`, cut right after [`MAX_ENTRY_PATH_BYTES`] when it's longer: still too
/// long, so the sanitizer quarantines it all the same, and the rest isn't held.
pub(super) fn held_name(name: &str) -> &str {
    if name.len() <= MAX_ENTRY_PATH_BYTES {
        return name;
    }
    let mut end = MAX_ENTRY_PATH_BYTES + 1;
    while !name.is_char_boundary(end) {
        end += 1;
    }
    &name[..end]
}

/// A format-neutral parsed entry: the fields every format's parser produces for
/// the shared tree builder. The per-format read handle (`H` in
/// `index::build_index`) travels alongside it, not inside.
pub(super) struct RawEntry {
    /// Raw, attacker-controlled entry name (pre-sanitization). `\` and `..` and
    /// absolute paths are handled by `sanitize_entry_name`, identically for
    /// every format — the Zip Slip defense is format-independent.
    pub name: String,
    pub is_dir: bool,
    /// Where it points, for a symlink; `None` for everything else.
    pub link: Option<LinkTarget>,
    /// Uncompressed size (0 for a dir/symlink is fine — dirs report `None`).
    /// `None` only where the format records no size at all (a single `.gz`), so
    /// the listing shows an unknown size rather than a made-up one.
    pub size: Option<u64>,
    pub compressed_size: u64,
    pub modified: Option<i64>,
    pub encrypted: bool,
    /// The POSIX permission bits the archive recorded, `None` when it recorded
    /// none. Each format's parser reads its own carrier (zip external
    /// attributes, the tar header, the 7z unix extension) and every one of them
    /// answers `None` rather than a plausible default.
    pub mode: Option<u32>,
    /// The xattrs the archive recorded on the entry itself (a tar's
    /// `SCHILY.xattr.*` pax records), already filtered to names a file may take
    /// and within the archive's [`XattrBudget`].
    pub xattrs: Vec<Xattr>,
    /// The xattrs a tar's `._name` entry spells, read during the one forward scan
    /// because the scan can't come back for them, within the [`XattrBudget`] too:
    /// if it pairs with a sibling, they're that sibling's. `None` for every other
    /// entry, and for one past [`crate::apple_double::MAX_SIDECAR_BYTES`].
    pub sidecar_xattrs: Option<Vec<Xattr>>,
}

impl RawEntry {
    /// Whether the archive recorded it as a symlink.
    pub(super) fn is_symlink(&self) -> bool {
        self.link.is_some()
    }

    /// An entry known by its name alone, for a count of what an archive holding it
    /// would take ([`super::ArchiveIndex::check_names`]).
    pub(super) fn named(name: &str, is_dir: bool) -> Self {
        Self {
            name: name.to_string(),
            is_dir,
            link: None,
            size: None,
            compressed_size: 0,
            modified: None,
            encrypted: false,
            mode: None,
            xattrs: Vec::new(),
            sidecar_xattrs: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_xattr_past_either_limit_is_dropped_and_a_smaller_one_still_fits() {
        let mut by_bytes = XattrBudget::new(10, usize::MAX);
        assert!(by_bytes.take(2, 5));
        assert!(!by_bytes.take(2, 2));
        assert!(by_bytes.take(2, 1));
        assert_eq!(by_bytes.dropped, 1);

        let mut by_count = XattrBudget::new(usize::MAX, 2);
        assert!(by_count.take(1, 0));
        assert!(by_count.take(1, 0));
        assert!(!by_count.take(1, 0));
        assert_eq!(by_count.dropped, 1);
    }

    #[test]
    fn a_list_whose_xattrs_are_all_dropped_holds_no_memory() {
        let xattrs = vec![
            Xattr {
                name: "user.x".into(),
                value: Vec::new(),
            };
            100
        ];
        let kept = XattrBudget::new(0, 0).keep(xattrs);
        assert_eq!((kept.len(), kept.capacity()), (0, 0));
    }
}
