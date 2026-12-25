//! The version-neutral RAR entry the walk produces and every read consumes.
//! RAR 5 and RAR 4 headers both land here, so the store, the readers, and the
//! one-pass producer never ask which version wrote an entry.

use super::super::link_target::LinkTarget;
use super::checksum::Expected;
use super::v5::FileEncryption;

/// One file header, as the readers need it.
#[derive(Debug, Clone)]
pub(super) struct Entry {
    /// The decoded stored name, before `sanitize_entry_name` (which `build_index`
    /// applies, like every format's).
    pub name: String,
    pub kind: Kind,
    /// Where a [`Kind::Symlink`] points; `None` for every other kind.
    pub link_target: Option<LinkTarget>,
    /// The unpacked size, `None` when the header says it's unknown.
    pub size: Option<u64>,
    /// Where the entry's packed data lies: one segment per part it's stored
    /// in, in order (one, unless the file is split across volumes).
    pub segments: Vec<Segment>,
    /// The packed data's whole length, every segment's together.
    pub packed_size: u64,
    pub method: Method,
    /// For a regular file, the index of the entry that opened its solid group:
    /// itself when it isn't solid, else the latest earlier non-solid file. Every
    /// regular file between that one and this is a member of the same group.
    /// `None` for a solid file with no earlier file to continue (`Corrupt` on
    /// read) and for every other kind.
    pub group_start: Option<usize>,
    pub encryption: Option<Encryption>,
    /// The data continues in a part the walk never read (a set whose last
    /// part says it isn't the last); a split file whose parts were all read
    /// has this clear.
    pub split_after: bool,
    /// The whole file's checksums: from its LAST part's header, since every
    /// earlier part's covers only that part's packed data (`Segment::packed`).
    pub checksums: Expected,
    pub modified: Option<i64>,
    pub mode: Option<u32>,
}

/// One run of an entry's packed data, in one part of the set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Segment {
    /// The part, by position in the set (0 is the file the user opened).
    pub volume: usize,
    /// Where the run starts in that part.
    pub offset: u64,
    pub len: u64,
    /// For every part but a split file's last, the checksums that part's
    /// header recorded, which cover THIS part's packed bytes (RAR 5's
    /// technote). `None` for the last part, whose header's checksums cover the
    /// whole unpacked file (`Entry::checksums`).
    pub packed: Option<Expected>,
}

impl Segment {
    /// An entry's first (often only) run: `len` bytes at `offset` in part
    /// `volume`.
    pub(super) fn first(volume: usize, offset: u64, len: u64) -> Self {
        Self {
            volume,
            offset,
            len,
            packed: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    File,
    Dir,
    /// A Unix or Windows symlink or a junction: lists as a link and has no bytes to
    /// read. Its data (RAR 4) is its target, read only as one (`Entry::link_target`).
    Symlink,
    /// A hard link or file copy: lists as a file and reads the target's bytes.
    /// The target is an EARLIER regular file's entry index, resolved once at
    /// parse; `None` (a later entry, a link, a directory, itself, or a name the
    /// sanitizer refused) reads as `Corrupt`.
    HardLink(Option<usize>),
}

/// How an entry's data is encrypted (`crypto.rs` decrypts it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Encryption {
    /// RAR 5's file encryption record (AES-256 for version 0).
    Rar5(FileEncryption),
    /// RAR 4's file flag 0x04, with the 8-byte salt RAR 2.9 and later record
    /// (file flag 0x400). The cipher depends on the entry's `UNP_VER`: AES-128
    /// from 29 on, RAR's own older ciphers below.
    Rar4 { salt: Option<[u8; 8]>, unp_ver: u8 },
}

/// How an entry's data is packed, raw from its header: `decode.rs` reads which
/// decoder (and what window) the compressed kinds need.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Method {
    /// Method 0 (RAR 4's `0x30`): the packed bytes are the file.
    Stored,
    /// RAR 5 compressed data, with the header's compression-information vint.
    Rar5(u64),
    /// RAR 4 compressed data, with the header's `UNP_VER` (the algorithm).
    Rar4 { unp_ver: u8 },
}
