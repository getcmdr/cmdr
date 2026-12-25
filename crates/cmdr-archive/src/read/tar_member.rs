//! What the tree keeps of one tar member: where its data lives, or why it has none.
//! Its own file, so the parse (`tar.rs`) and the hard links (`tar_links.rs`) share it
//! without needing each other.

use std::sync::Arc;

use super::error::ArchiveError;
use super::tar_sparse::SparseMap;

/// One tar member's read handle. A hard link has its target's.
pub(super) struct TarMember {
    pub(super) data: Result<Stored, Unreadable>,
}

/// Where a member's data lives.
#[derive(Clone)]
pub(super) struct Stored {
    /// Byte offset of the member's DATA. For a plain `.tar` this is a real file
    /// offset (used for the random-access read). For a compressed tar it's the
    /// offset in the DECOMPRESSED stream, which the prefix decode matches the
    /// member by: unique per member, so the later of two same-named members (the
    /// one the tree keeps) is the one served, where a name match finds the first.
    pub(super) offset: u64,
    /// Where a sparse file's stored bytes go. Without one the data is the file.
    pub(super) sparse: Option<Arc<SparseMap>>,
}

/// Why a member that's listed has no contents to give: it lists with no size, and
/// its read fails, ❌ never as an empty file or a guess.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Unreadable {
    /// A hard link whose target isn't in the archive before it.
    LeadsNowhere,
    /// Its pax header has a record that can't be read, which may have said
    /// anything about it.
    DamagedRecords,
    /// A sparse file whose map can't be read, or doesn't add up.
    DamagedMap,
    /// The rest of a file that starts in another volume of a multi-volume tar.
    Continued,
}

impl Unreadable {
    /// The error a read of such a member fails with. ❌ Not a `From` for [`ArchiveError`]:
    /// that makes the error type depend on tars (`module-cycles`).
    pub(super) fn error(self) -> ArchiveError {
        let what = match self {
            Unreadable::LeadsNowhere => "a hard link whose target isn't an earlier file of the archive",
            Unreadable::DamagedMap => "a sparse file whose map of what goes where doesn't add up",
            Unreadable::Continued => "a file that starts in another volume of the archive",
            Unreadable::DamagedRecords => "a pax header holds a record that can't be read",
        };
        ArchiveError::Corrupt(what.to_string())
    }
}
