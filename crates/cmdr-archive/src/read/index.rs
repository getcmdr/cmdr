//! The parsed archive index: a synthetic directory tree plus the query surface
//! the volume layer reads. Format-agnostic — zip, tar, 7z, LZH, a cabinet, RAR,
//! and a single compressed file all feed the same tree.
//!
//! Each format's `parse` (in [`super::zip`] / [`super::tar`] / [`super::sevenz`])
//! produces a `Vec<(RawEntry, H)>` — a format-neutral [`RawEntry`] (the parser
//! contract in [`super::raw`]) plus a per-format read handle `H`. [`build_index`]
//! then does the format-independent
//! work over any `H`:
//!
//! 1. sanitize each name (Zip Slip defense, see [`super::name`]), and
//! 2. [`build_tree`] synthesizes the directory hierarchy from the entry path
//!    prefixes — most archives carry no explicit directory entries, so the tree
//!    is inferred from `a/b/c.txt` implying `a/` and `a/b/`.
//!
//! The pruned handle map is wrapped into an [`EntryStore`] variant, the one place
//! that dispatches per format: [`ArchiveIndex::open_read`] opens a streaming
//! reader through it, and [`ArchiveIndex::open_subtree_extract`] picks the
//! format's one-pass producer for [`super::extract`]'s channel.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::metadata::Xattr;
use cmdr_fs::rt::Runtime;

use super::compressed::OuterFile;
use super::error::ArchiveError;
use super::extract::{SubtreeExtractReader, SubtreeMember};
use super::format::ArchiveFormat;
use super::link_target::{LinkTarget, TargetsInData};
use super::name::{QuarantineReason, SanitizedName, sanitize_entry_name};
use super::raw::{PathBudget, RawEntry, TreeLimits, held_name};
use super::reader::ArchiveEntryReader;
use super::sidecars::{self, EntryRole, HeldXattrs, LazySidecar, SidecarLayout};
use super::source::ArchiveByteSource;
use super::unlisted::UnlistedFiles;
use crate::apple_double::{self, MacosxEntry};

/// One node in the synthetic tree: a file, a directory (explicit or implied),
/// or a symlink. Archive-native — the volume layer maps this onto `FileEntry`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveNode {
    /// Final path component (the display name).
    pub name: String,
    /// Full inner path relative to the archive root, `/`-separated, no leading
    /// or trailing slash. The root directory is the empty string.
    pub path: String,
    /// Whether this node is a directory, explicit in the archive or implied by
    /// a deeper entry's path.
    pub is_dir: bool,
    /// Whether the archive recorded this entry as a symlink.
    pub is_symlink: bool,
    /// Uncompressed size in bytes. `None` for directories (synthetic dirs have
    /// no size; explicit dir entries carry a zero size we still report as None).
    pub size: Option<u64>,
    /// Compressed size in bytes. `None` for directories.
    pub compressed_size: Option<u64>,
    /// Last-modified time as a Unix timestamp in seconds. `None` for synthetic
    /// directories (inferred, so no real timestamp).
    pub modified: Option<i64>,
    /// Whether extracting this entry is blocked because it's encrypted.
    pub encrypted: bool,
    /// The POSIX permission bits (`0o777` and below) the archive recorded, when
    /// it recorded any. `None` for a synthetic directory and for a format or a
    /// writer that stores no unix mode, which is the honest answer: a
    /// Windows-made zip knows about a read-only flag and nothing else.
    ///
    /// The volume layer maps this onto `FileEntry::permissions`, and the copy
    /// engine puts it on what an extract writes, so a `None` guessed at as
    /// `0o644` would be a claim about the source that nobody made.
    pub mode: Option<u32>,
}

/// What the tree holds for one node. Its path is the map key and its name the
/// path's last part, so a path is stored once however many places name it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct NodeFacts {
    is_dir: bool,
    is_symlink: bool,
    size: Option<u64>,
    compressed_size: Option<u64>,
    modified: Option<i64>,
    encrypted: bool,
    mode: Option<u32>,
}

impl NodeFacts {
    /// A directory dated `modified` (`None` for one only implied by a deeper
    /// entry's path). Nothing recorded a mode for a synthesized one.
    fn dir(modified: Option<i64>) -> Self {
        Self {
            is_dir: true,
            is_symlink: false,
            size: None,
            compressed_size: None,
            modified,
            encrypted: false,
            mode: None,
        }
    }

    /// The node as callers see it, at `path`.
    fn at(&self, path: &str) -> ArchiveNode {
        ArchiveNode {
            name: leaf_name(path).to_string(),
            path: path.to_string(),
            is_dir: self.is_dir,
            is_symlink: self.is_symlink,
            size: self.size,
            compressed_size: self.compressed_size,
            modified: self.modified,
            encrypted: self.encrypted,
            mode: self.mode,
        }
    }
}

/// The lightweight, pure input to [`build_tree`]: one accepted entry, already
/// sanitized. Decoupled from `rc_zip::Entry` so the tree builder can be tested
/// with hand-built seeds (no zip bytes, no field-heavy `Entry` construction).
#[derive(Debug, Clone)]
struct NodeSeed {
    /// Sanitized inner path: non-empty, no leading/trailing slash, no `..`.
    path: Arc<str>,
    facts: NodeFacts,
}

/// Where a file comes in a one-pass extract's decode, comparable only within
/// one call of [`ArchiveIndex::stream_positions`]: the lower comes first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct StreamPosition(u64, u64);

/// The per-format read handles, keyed by sanitized inner path. Each variant
/// knows how to open a streaming reader for one entry; [`Self::open_read`]
/// dispatches. The zip store IS the rc-zip entry map; tar and 7z carry their own
/// location/metadata handles plus the format state their reader needs.
pub(super) enum EntryStore {
    Zip(HashMap<Arc<str>, super::zip::ZipHandle>),
    Tar(super::tar::TarStore),
    SevenZ(super::sevenz::SevenZStore),
    Compressed(super::compressed::CompressedStore),
    Lha(super::lha::LhaStore),
    Cab(super::cab::CabStore),
    Rar(super::rar::RarStore),
}

impl EntryStore {
    /// The length a read of a file whose tree size is `size` declares: the size
    /// itself wherever the archive records it exactly, which is every format but
    /// a single compressed file whose header records none or only a first frame's,
    /// and a RAR entry whose header says its size is unknown (`None`: read to the
    /// stream's end), or a tar's member without contents to give (its read fails, `tar_member::Unreadable`).
    fn declared_length(&self, size: Option<u64>) -> Option<u64> {
        match self {
            EntryStore::Compressed(store) => store.declared_length(size),
            // The tree holds `None` only for an entry of unknown size, and for a
            // tar's member without contents to give.
            EntryStore::Rar(_) | EntryStore::Tar(_) => size,
            EntryStore::Zip(_) | EntryStore::SevenZ(_) | EntryStore::Lha(_) | EntryStore::Cab(_) => {
                Some(size.unwrap_or(0))
            }
        }
    }

    /// Where each of the normalized `files` (path and size) comes in a one-pass
    /// extract over all of them (see [`ArchiveIndex::stream_positions`]). `None`
    /// for a store with no one-pass producer (zip, LHA, a single compressed file)
    /// and for a path the store doesn't hold.
    fn stream_positions(&self, files: &[(&str, u64)]) -> Vec<Option<StreamPosition>> {
        let widen = |at: usize| u64::try_from(at).unwrap_or(u64::MAX);
        let each = |position: &dyn Fn(&str) -> Option<StreamPosition>| -> Vec<Option<StreamPosition>> {
            files.iter().map(|(path, _)| position(path)).collect()
        };
        match self {
            EntryStore::Tar(store) => store
                .stream_positions(files)
                .into_iter()
                .map(|position| position.map(|at| StreamPosition(0, at)))
                .collect(),
            EntryStore::SevenZ(store) => {
                each(&|inner| store.stream_position(inner).map(|at| StreamPosition(0, widen(at))))
            }
            EntryStore::Cab(store) => each(&|inner| {
                store
                    .stream_position(inner)
                    .map(|(folder, offset)| StreamPosition(u64::from(folder), u64::from(offset)))
            }),
            EntryStore::Rar(store) => {
                each(&|inner| store.stream_position(inner).map(|at| StreamPosition(0, widen(at))))
            }
            EntryStore::Zip(_) | EntryStore::Compressed(_) | EntryStore::Lha(_) => vec![None; files.len()],
        }
    }

    /// Why a one-pass extract can't take the file at `inner`, which has no
    /// [declared length](Self::declared_length).
    fn unsized_member_error(&self, inner: &str) -> ArchiveError {
        if let EntryStore::Tar(store) = self
            && let Err(why) = store.data(inner)
        {
            return why;
        }
        ArchiveError::Unsupported("a one-pass extract of a file whose size the archive doesn't record".to_string())
    }

    /// Opens a streaming reader for the file at the already-normalized `inner`
    /// path. The caller ([`ArchiveIndex::open_read`]) has confirmed it's a file,
    /// not a directory, and passes its [`declared_length`](Self::declared_length)
    /// so every format reports the same uncompressed total for progress.
    /// `password` decrypts an encrypted zip entry (ZipCrypto or WinZip AES) or a
    /// content-encrypted 7z entry; it's ignored for a plaintext entry and for tar
    /// (never encrypted). Maps a missing handle to `NotFound`. The decode runs on
    /// `runtime`'s blocking pool.
    pub(super) fn open_read(
        &self,
        inner: &str,
        length: Option<u64>,
        source: Arc<dyn ArchiveByteSource>,
        password: Option<&str>,
        runtime: &Runtime,
    ) -> Result<ArchiveEntryReader, ArchiveError> {
        match self {
            EntryStore::Zip(files) => {
                let handle = files
                    .get(inner)
                    .ok_or_else(|| ArchiveError::NotFound(inner.to_string()))?;
                super::zip::open_read(handle, source, password.map(str::as_bytes), runtime)
            }
            EntryStore::Tar(store) => store.open_read(inner, length.unwrap_or(0), source, runtime),
            EntryStore::SevenZ(store) => store.open_read(inner, length.unwrap_or(0), source, password, runtime),
            EntryStore::Compressed(store) => store.open_read(inner, length, source, runtime),
            EntryStore::Lha(store) => store.open_read(inner, length.unwrap_or(0), source, runtime),
            EntryStore::Cab(store) => store.open_read(inner, length.unwrap_or(0), source, runtime),
            EntryStore::Rar(store) => store.open_read(inner, length, source, password, runtime),
        }
    }

    /// Opens the data of the link at `inner`, which is its target: a zip's or a RAR 4's
    /// ([`LinkTarget::InData`]). A 7z's are read together ([`super::links`]).
    pub(super) fn open_link_data(
        &self,
        inner: &str,
        length: Option<u64>,
        source: Arc<dyn ArchiveByteSource>,
        password: Option<&str>,
        runtime: &Runtime,
    ) -> Result<ArchiveEntryReader, ArchiveError> {
        match self {
            EntryStore::Rar(store) => store.open_link_data(inner, source, password, runtime),
            _ => self.open_read(inner, length, source, password, runtime),
        }
    }

    /// Spawns the one-pass subtree producer for this store's format over
    /// `source`, emitting every file in `wanted` (inner path → the member the
    /// tree describes) in archive order (see [`super::extract`]).
    ///
    /// Only sequential formats have a producer; a random-access store (zip, plain
    /// tar) yields nothing — the copy planner never routes those here (it gates on
    /// [`Volume::extraction_is_sequential`](cmdr_fs::volume::Volume::extraction_is_sequential)),
    /// so an empty stream is the correct defensive fallback. The producer runs on
    /// `runtime`'s blocking pool, detached: it ends when the reader drops.
    pub(super) fn spawn_subtree_extract(
        &self,
        source: Arc<dyn ArchiveByteSource>,
        wanted: HashMap<String, SubtreeMember>,
        password: Option<&str>,
        runtime: &Runtime,
    ) -> SubtreeExtractReader {
        let (reader, sink) = SubtreeExtractReader::channel();
        match self {
            EntryStore::Tar(store) => store.spawn_subtree_extract(source, wanted, sink, runtime),
            EntryStore::SevenZ(store) => store.spawn_subtree_extract(source, wanted, password, sink, runtime),
            EntryStore::Cab(store) => {
                let job = store.subtree_job(wanted);
                drop(runtime.spawn_blocking(move || super::cab::stream_subtree(source, job, &sink)));
            }
            EntryStore::Rar(store) => store.spawn_subtree_extract(source, wanted, password, sink, runtime),
            // Random-access, or a single compressed file (one member, whose
            // per-entry read is already the one pass): no one-pass producer.
            // Dropping `sink` closes the channel, so the reader yields no members.
            EntryStore::Zip(_) | EntryStore::Lha(_) | EntryStore::Compressed(_) => drop(sink),
        }
        reader
    }
}

/// The output of the shared tree builder plus the pruned per-format handle map,
/// before it's wrapped into an [`ArchiveIndex`] with a concrete [`EntryStore`].
pub(super) struct BuiltIndex<H> {
    nodes: HashMap<Arc<str>, NodeFacts>,
    children: HashMap<Arc<str>, Vec<Arc<str>>>,
    quarantined: Vec<(String, QuarantineReason)>,
    unlisted_files: usize,
    has_encrypted: bool,
    /// Read handles for the entries that ended up as real file nodes, plus each
    /// lazy sidecar's (keyed by the sidecar's own path, which no node has).
    files: HashMap<Arc<str>, H>,
    held_xattrs: HashMap<String, Vec<Xattr>>,
    lazy_sidecars: HashMap<String, LazySidecar>,
    link_targets: HashMap<Arc<str>, LinkTarget>,
}

impl<H> BuiltIndex<H> {
    /// Wraps the built tree into an [`ArchiveIndex`], turning the handle map into
    /// a concrete [`EntryStore`] via `wrap`.
    pub(super) fn into_index(self, wrap: impl FnOnce(HashMap<Arc<str>, H>) -> EntryStore) -> ArchiveIndex {
        ArchiveIndex {
            nodes: self.nodes,
            children: self.children,
            quarantined: self.quarantined,
            unlisted_files: self.unlisted_files,
            has_encrypted: self.has_encrypted,
            held_xattrs: self.held_xattrs,
            lazy_sidecars: self.lazy_sidecars,
            link_targets: self.link_targets,
            targets_in_data: TargetsInData::new(),
            store: wrap(self.files),
        }
    }
}

/// A parsed archive index: the synthetic tree plus the per-file read handles.
/// Format-agnostic — the tree query surface is shared, and the format-specific
/// read handles live behind [`EntryStore`]. Cheap to share (`Arc`) and immutable
/// once built.
pub struct ArchiveIndex {
    /// Every node (files and directories, including the root) by inner path. Each
    /// path is one shared string, here, in `children`, and in the store.
    nodes: HashMap<Arc<str>, NodeFacts>,
    /// Directory path -> its children's inner paths, pre-sorted (directories
    /// first, then case-insensitive by name).
    children: HashMap<Arc<str>, Vec<Arc<str>>>,
    /// Raw names dropped by the sanitizer, with the reason. Kept for diagnostics
    /// and tests (a hostile `../evil` never reaches the tree, but we record it).
    quarantined: Vec<(String, QuarantineReason)>,
    /// How many files the tree has no node for ([`Self::unlisted_files`]).
    unlisted_files: usize,
    has_encrypted: bool,
    /// The xattrs the parse already read for an item, by its inner path: a tar's
    /// pax records and paired `._name` sidecars.
    held_xattrs: HashMap<String, Vec<Xattr>>,
    /// A zip item's `__MACOSX` sidecar, by the item's inner path, read when the
    /// item is copied ([`Self::item_xattrs`]).
    lazy_sidecars: HashMap<String, LazySidecar>,
    /// Where each link points, as far as the parse knows ([`Self::link_target`]).
    link_targets: HashMap<Arc<str>, LinkTarget>,
    /// The targets a 7z keeps as data, once they've been read.
    targets_in_data: TargetsInData,
    /// The per-format read handles for readable (non-directory) entries, and
    /// for each lazy sidecar.
    store: EntryStore,
}

impl std::fmt::Debug for ArchiveIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ArchiveIndex")
            .field("nodes", &self.nodes.len())
            .field("quarantined", &self.quarantined.len())
            .field("has_encrypted", &self.has_encrypted)
            .field("held_xattrs", &self.held_xattrs.len())
            .field("lazy_sidecars", &self.lazy_sidecars.len())
            .finish()
    }
}

impl ArchiveIndex {
    /// Parses `source` into an index for the given `format`: reads the format's
    /// directory (zip central directory, one tar scan, or the 7z header),
    /// sanitizes names identically for every format, and synthesizes the tree.
    ///
    /// `password` is needed only to build the index of a HEADER-encrypted 7z
    /// (`-mhe=on`), whose metadata is itself encrypted. Browsing every other
    /// archive needs none: a zip's names live in the plaintext central directory,
    /// a content-encrypted 7z has a plaintext header, and decryption happens later,
    /// per entry, at [`open_read`](Self::open_read).
    pub fn parse(
        source: Arc<dyn ArchiveByteSource>,
        format: ArchiveFormat,
        password: Option<&str>,
    ) -> Result<Self, ArchiveError> {
        Self::parse_named(source, format, password, "", None)
    }

    /// [`parse`](Self::parse), told the archive file's own name (`archive_name`,
    /// no directory part) and date (`archive_modified`, Unix seconds), which a
    /// single compressed file ([`ArchiveFormat::Compressed`]) names and dates its
    /// one entry from when its stream records neither (`notes.txt.gz` holds
    /// `notes.txt`). Every other format ignores both. The index cache passes them
    /// on every parse; without a name, a single compressed file only opens when
    /// its stream names its file (gzip's FNAME).
    pub fn parse_named(
        source: Arc<dyn ArchiveByteSource>,
        format: ArchiveFormat,
        password: Option<&str>,
        archive_name: &str,
        archive_modified: Option<i64>,
    ) -> Result<Self, ArchiveError> {
        let outer = OuterFile {
            name: archive_name,
            modified: archive_modified,
        };
        match format {
            // A document container IS a zip, so it reads through the identical
            // path. The two part company only on the write side (no sidecars
            // go into a document, and Compress never creates one).
            ArchiveFormat::Zip | ArchiveFormat::Ooxml => {
                let entries = super::zip::parse(source.as_ref())?;
                Ok(build_index(entries, SidecarLayout::MacosxFolder)?.into_index(EntryStore::Zip))
            }
            ArchiveFormat::Tar(codec) => {
                let entries = super::tar::parse(source, codec)?;
                Ok(build_index(entries, SidecarLayout::Siblings)?
                    .into_index(|members| EntryStore::Tar(super::tar::TarStore::new(codec, members))))
            }
            ArchiveFormat::SevenZ => {
                let (entries, meta) = super::sevenz::parse(source, password)?;
                Ok(build_index(entries, SidecarLayout::None)?
                    .into_index(|members| EntryStore::SevenZ(super::sevenz::SevenZStore::new(meta, members))))
            }
            ArchiveFormat::Lha => {
                let entries = super::lha::parse(source.as_ref())?;
                Ok(build_index(entries, SidecarLayout::None)?
                    .into_index(|members| EntryStore::Lha(super::lha::LhaStore::new(members))))
            }
            ArchiveFormat::Cab => {
                let (entries, layout) = super::cab::parse(source.as_ref())?;
                Ok(build_index(entries, SidecarLayout::None)?
                    .into_index(|members| EntryStore::Cab(super::cab::CabStore::new(layout, members))))
            }
            ArchiveFormat::Compressed(compression) => {
                let parsed = super::compressed::parse(source, compression, outer)?;
                let exact = parsed.size_is_exact;
                Ok(build_index(parsed.entries, SidecarLayout::None)?.into_index(|members| {
                    EntryStore::Compressed(super::compressed::CompressedStore::new(compression, members, exact))
                }))
            }
            // A multi-volume set's later parts are named after the first.
            ArchiveFormat::Rar => Self::from_rar(super::rar::parse(source.as_ref(), archive_name, password)?),
        }
    }

    /// The tree over a RAR parse (no AppleDouble convention, like 7z), apart so a
    /// test can parse in a fixed zone (`rar::parse_in`: RAR 4 times are wall clocks).
    pub(super) fn from_rar((entries, parsed): super::rar::Parsed) -> Result<Self, ArchiveError> {
        Ok(build_index(entries, SidecarLayout::None)?
            .into_index(|files| EntryStore::Rar(super::rar::RarStore::new(parsed, files))))
    }

    /// Lists the children of the directory at `inner_path`. Returns `None` if
    /// the path doesn't exist or isn't a directory. An empty directory returns
    /// `Some(vec![])`. Children are directories-first, then name-sorted.
    pub fn list(&self, inner_path: &str) -> Option<Vec<ArchiveNode>> {
        let key = normalize_lookup(inner_path);
        // A path is a listable directory iff it has a directory node.
        if !self.nodes.get(key).is_some_and(|n| n.is_dir) {
            return None;
        }
        let child_paths = match self.children.get(key) {
            Some(paths) => paths,
            None => return Some(Vec::new()),
        };
        Some(
            child_paths
                .iter()
                .filter_map(|path| Some(self.nodes.get(path)?.at(path)))
                .collect(),
        )
    }

    /// Metadata for the node at `inner_path` (a file or a directory), or `None`
    /// if nothing exists there. The archive root (`""`) is a directory node.
    pub fn get(&self, inner_path: &str) -> Option<ArchiveNode> {
        let key = normalize_lookup(inner_path);
        self.nodes.get(key).map(|node| node.at(key))
    }

    /// Whether `inner_path` exists in the archive.
    pub fn exists(&self, inner_path: &str) -> bool {
        self.nodes.contains_key(normalize_lookup(inner_path))
    }

    /// `Some(true)` if `inner_path` is a directory, `Some(false)` if a file,
    /// `None` if it doesn't exist.
    pub fn is_directory(&self, inner_path: &str) -> Option<bool> {
        self.nodes.get(normalize_lookup(inner_path)).map(|n| n.is_dir)
    }

    /// This zip's tree as it reads once the FILE entries at `files` are gone,
    /// parsed again from `source`, the bytes this index came from: what the
    /// tree hid beneath them (an entry under a file) shows. It's what an edit
    /// that replaces such a file with a folder will hold, since that edit keeps
    /// those entries (`Changeset::replaced_files`), so the edit plans against
    /// it. A path that isn't a zip file node here is ignored.
    pub fn zip_without_files(&self, source: &dyn ArchiveByteSource, files: &[String]) -> Result<Self, ArchiveError> {
        let gone: HashSet<u64> = files.iter().filter_map(|file| self.zip_header_offset(file)).collect();
        let entries = super::zip::parse(source)?
            .into_iter()
            .filter(|(_, handle)| !gone.contains(&handle.header_offset()))
            .collect();
        Ok(build_index(entries, SidecarLayout::MacosxFolder)?.into_index(EntryStore::Zip))
    }

    /// Whether two of this zip's entries share bytes: some entry's local header and compressed data
    /// run past where the next entry's local header starts (or two entries start at the same place).
    /// An honest zip lays its entries end to end; overlap is how a "zip quine" or an overlapping
    /// bomb gets a few kilobytes of data to unpack to gigabytes. A lower bound (the 30-byte fixed
    /// header plus the compressed size; the name and extra field only add to it), so an honest zip
    /// never trips it. `false` for every other format.
    pub fn zip_entries_overlap(&self) -> bool {
        let EntryStore::Zip(files) = &self.store else {
            return false;
        };
        const LOCAL_HEADER_FIXED: u64 = 30;
        let mut spans: Vec<(u64, u64)> = files
            .iter()
            .map(|(path, handle)| {
                let packed = self.nodes.get(path).and_then(|node| node.compressed_size).unwrap_or(0);
                (handle.header_offset(), LOCAL_HEADER_FIXED.saturating_add(packed))
            })
            .collect();
        spans.sort_unstable();
        spans
            .windows(2)
            .any(|pair| pair[0].0.saturating_add(pair[0].1) > pair[1].0)
    }

    /// Where the local header of the zip entry behind the FILE node at
    /// `inner_path` starts, or `None` when there's no such zip file node.
    pub(super) fn zip_header_offset(&self, inner_path: &str) -> Option<u64> {
        match &self.store {
            EntryStore::Zip(files) => files
                .get(normalize_lookup(inner_path))
                .map(super::zip::ZipHandle::header_offset),
            EntryStore::Tar(_)
            | EntryStore::SevenZ(_)
            | EntryStore::Compressed(_)
            | EntryStore::Lha(_)
            | EntryStore::Cab(_)
            | EntryStore::Rar(_) => None,
        }
    }

    /// The later parts of a multi-volume archive as the parse read them, empty
    /// for an archive held in one file: what the index cache checks before it
    /// trusts this index again, and what the content watch watches beside the
    /// first part.
    pub(crate) fn later_parts(&self) -> &[super::source::PartStamp] {
        match &self.store {
            EntryStore::Rar(store) => store.later_parts(),
            EntryStore::Zip(_)
            | EntryStore::Tar(_)
            | EntryStore::SevenZ(_)
            | EntryStore::Compressed(_)
            | EntryStore::Lha(_)
            | EntryStore::Cab(_) => &[],
        }
    }

    /// Whether the archive contains any encrypted entry. Browsing still works
    /// (names live in the central directory); this lets the volume layer warn
    /// or gate extraction up front.
    pub fn has_encrypted_entries(&self) -> bool {
        self.has_encrypted
    }

    /// Names the sanitizer dropped, with the reason. Empty for a clean archive.
    pub fn quarantined(&self) -> &[(String, QuarantineReason)] {
        &self.quarantined
    }

    /// How many files the archive holds that this tree can't show, so no copy brings them along:
    /// ones with a name the sanitizer refused, ones whose place another entry takes (a file
    /// stored beneath a file, or at a folder's own path), and real files in a zip's hidden
    /// `__MACOSX` folder.
    ///
    /// Files only: a tar of `.` opens with a `./` entry the sanitizer refuses as empty, and a
    /// folder holds no contents to miss. An older version of a file under the same name isn't
    /// counted either: the newer one is there.
    pub fn unlisted_files(&self) -> usize {
        self.unlisted_files
    }

    /// Whether the zip's file entry stored as `raw_name` is one [`Self::unlisted_files`] counts, or
    /// the sidecar of one. Nobody saw it, so no edit may take it along or change it.
    pub(crate) fn leaves_out(&self, raw_name: &str) -> bool {
        let SanitizedName::Accepted(path) = sanitize_entry_name(raw_name) else {
            return true;
        };
        match apple_double::classify_macosx(&path) {
            MacosxEntry::Outside => self.is_beneath_a_file(&path) || self.is_directory(&path) == Some(true),
            MacosxEntry::Sidecar(target) => self.is_beneath_a_file(&target),
            MacosxEntry::Other => !apple_double::is_macos_metadata(&path),
        }
    }

    fn is_beneath_a_file(&self, path: &str) -> bool {
        path.match_indices('/')
            .any(|(end, _)| self.is_directory(&path[..end]) == Some(false))
    }

    /// Opens a streaming, chunk-by-chunk reader over the decompressed bytes of
    /// the file at `inner_path`, pulling compressed bytes from `source`.
    ///
    /// Errors: `NotFound` (no such path), `IsADirectory` (path is a directory),
    /// `Encrypted` (encrypted, no `password` supplied), `WrongPassword` (the
    /// supplied one didn't work). Decompression runs off the async executor, on
    /// `runtime`'s blocking pool (the host's); see [`ArchiveEntryReader`].
    pub fn open_read(
        &self,
        inner_path: &str,
        source: Arc<dyn ArchiveByteSource>,
        password: Option<&str>,
        runtime: &Runtime,
    ) -> Result<ArchiveEntryReader, ArchiveError> {
        let key = normalize_lookup(inner_path);
        let node = self
            .nodes
            .get(key)
            .ok_or_else(|| ArchiveError::NotFound(key.to_string()))?;
        if node.is_dir {
            return Err(ArchiveError::IsADirectory(key.to_string()));
        }
        if node.is_symlink {
            return Err(ArchiveError::IsALink(key.to_string()));
        }
        // ❗ Only a node opens: a sidecar's handle sits in the store too, keyed
        // by its hidden path, and must stay as unreachable as it is unlisted.
        let length = self.store.declared_length(node.size);
        self.store.open_read(key, length, source, password, runtime)
    }

    /// The size a copy can count on for a file the tree lists at `size`: exact
    /// wherever the archive records it so, `None` for a single compressed file
    /// whose header records none or only a first frame's (a `zstd -k` file's),
    /// which the listing shows but no read promises. A copy's scan counts that
    /// as nothing (`transfer/volume/DETAILS.md` § "A source of unknown length").
    pub fn copy_size(&self, size: Option<u64>) -> Option<u64> {
        self.store.declared_length(size)
    }

    /// How many files a copy of `inner_path` (a file, or a folder's subtree)
    /// can't know the length of before it reads them: only a single compressed
    /// file whose format records no exact size has one. Read from the index,
    /// no I/O (`Volume::unknown_length_files`).
    pub fn unknown_length_files(&self, inner_path: &str) -> usize {
        self.files_under(normalize_lookup(inner_path))
            .filter(|(_, node)| self.store.declared_length(node.size).is_none())
            .count()
    }

    /// Where each of the files at `inner_paths` comes in a one-pass extract over
    /// all of them ([`Self::open_members_extract`]): of two, the one with the
    /// lower position is yielded first. Asked for all at once, because which
    /// names of a tar's hard-linked file are wanted decides when each one comes.
    /// Read from the index, no I/O. `None` for a format with no one-pass extract
    /// and for a path that isn't a file here.
    pub(crate) fn stream_positions(&self, inner_paths: &[&str]) -> Vec<Option<StreamPosition>> {
        let files: Vec<(&str, u64)> = inner_paths
            .iter()
            .map(|path| {
                let key = normalize_lookup(path);
                (key, self.nodes.get(key).and_then(|node| node.size).unwrap_or(0))
            })
            .collect();
        self.store.stream_positions(&files)
    }

    /// Every FILE node at or under `root` (a file root is just itself), with its
    /// inner path. Directories carry no bytes, so they're never yielded.
    fn files_under<'a>(&'a self, root: &'a str) -> impl Iterator<Item = (&'a str, &'a NodeFacts)> + 'a {
        let mut pending: Vec<&'a str> = Vec::new();
        let mut files: Vec<(&'a str, &'a NodeFacts)> = Vec::new();
        match self.nodes.get_key_value(root) {
            Some((path, node)) if !node.is_dir => files.push((&**path, node)),
            Some(_) => pending.push(root),
            None => {}
        }
        std::iter::from_fn(move || {
            loop {
                if let Some(file) = files.pop() {
                    return Some(file);
                }
                let dir = pending.pop()?;
                for child in self.children.get(dir).into_iter().flatten() {
                    match self.nodes.get(child) {
                        Some(node) if node.is_dir => pending.push(&**child),
                        Some(node) => files.push((&**child, node)),
                        None => {}
                    }
                }
            }
        })
    }

    /// What the parse knows of where the link node at `path` points.
    pub(super) fn held_link_target(&self, path: &str) -> Option<&LinkTarget> {
        self.link_targets.get(path)
    }

    /// The per-format read handles.
    pub(super) fn store(&self) -> &EntryStore {
        &self.store
    }

    /// What [`Self::link_target`] read from a 7z's data.
    pub(super) fn targets_in_data(&self) -> &TargetsInData {
        &self.targets_in_data
    }

    /// Every link whose target is its data, with that data's size.
    pub(super) fn links_in_data(&self) -> impl Iterator<Item = (&str, u64)> {
        self.link_targets
            .iter()
            .filter(|(_, target)| **target == LinkTarget::InData)
            .filter_map(|(path, _)| Some((&**path, self.nodes.get(path)?.size?)))
    }

    /// Whether the item at `inner_path` carries xattrs from a sidecar or a pax
    /// record, so a caller can skip opening a byte source for one that doesn't.
    pub fn has_carried_xattrs(&self, inner_path: &str) -> bool {
        let key = normalize_lookup(inner_path);
        self.held_xattrs.contains_key(key) || self.lazy_sidecars.contains_key(key)
    }

    /// The xattrs the archive carries for the item at `inner_path` (a file or a
    /// folder): what the parse held for it, plus its zip sidecar, read now
    /// through `source`. Total: a sidecar that's missing, too big, encrypted
    /// without `password`, or malformed adds nothing and is logged, ❌ never an
    /// error, because the item's bytes are the copy.
    ///
    /// One read of the sidecar entry, buffered whole: it's metadata, and capped
    /// at [`apple_double::MAX_SIDECAR_BYTES`] whatever size the archive claims.
    pub async fn item_xattrs(
        &self,
        inner_path: &str,
        source: Arc<dyn ArchiveByteSource>,
        password: Option<&str>,
        runtime: &Runtime,
    ) -> Vec<Xattr> {
        let key = normalize_lookup(inner_path);
        let mut xattrs = self.held_xattrs.get(key).cloned().unwrap_or_default();
        if let Some(sidecar) = self.lazy_sidecars.get(key)
            && let Some(bytes) = self.read_sidecar(sidecar, source, password, runtime).await
        {
            for xattr in apple_double::parse(&bytes) {
                if !xattrs.iter().any(|held| held.name == xattr.name) {
                    xattrs.push(xattr);
                }
            }
        }
        xattrs
    }

    /// The names of the xattrs the archive carries for the item at `inner_path`, or `None` when
    /// its sidecar couldn't be read whole: [`item_xattrs`](Self::item_xattrs) for a caller about
    /// to delete the item, which mustn't take "couldn't read" for "none".
    pub(crate) async fn item_xattr_names(
        &self,
        inner_path: &str,
        source: Arc<dyn ArchiveByteSource>,
        password: Option<&str>,
        runtime: &Runtime,
    ) -> Option<Vec<String>> {
        let key = normalize_lookup(inner_path);
        let mut xattrs = self.held_xattrs.get(key).cloned().unwrap_or_default();
        if let Some(sidecar) = self.lazy_sidecars.get(key) {
            let bytes = self.read_sidecar(sidecar, source, password, runtime).await?;
            xattrs.extend(apple_double::parse_known(&bytes)?);
        }
        Some(
            xattrs
                .into_iter()
                .filter(|xattr| apple_double::would_be_missed(&xattr.name.to_string_lossy(), &xattr.value))
                .map(|xattr| xattr.name.to_string_lossy().into_owned())
                .collect(),
        )
    }

    /// `sidecar`'s bytes, or `None` (logged) when it can't be read whole within
    /// the cap. The claimed size is checked BEFORE the entry opens, so an
    /// oversized sidecar never starts a decode.
    async fn read_sidecar(
        &self,
        sidecar: &LazySidecar,
        source: Arc<dyn ArchiveByteSource>,
        password: Option<&str>,
        runtime: &Runtime,
    ) -> Option<Vec<u8>> {
        if !sidecar.claimed_size_fits() {
            return None;
        }
        let reader = match self
            .store
            .open_read(&sidecar.key, Some(sidecar.size), source, password, runtime)
        {
            Ok(reader) => reader,
            Err(e) => {
                log::debug!(target: "archive", "Couldn't open the sidecar {}: {e}", LogPrivate::file_path(&*sidecar.key), e = LogError(&e));
                return None;
            }
        };
        sidecar.read_capped(reader).await
    }

    /// Opens a ONE-PASS extractor over the file subtree rooted at `inner_path`:
    /// [`open_members_extract`](Self::open_members_extract) with one root.
    pub fn open_subtree_extract(
        &self,
        inner_path: &str,
        source: Arc<dyn ArchiveByteSource>,
        password: Option<&str>,
        runtime: &Runtime,
    ) -> SubtreeExtractReader {
        self.open_members_extract(&[inner_path], source, password, runtime)
    }

    /// Opens a ONE-PASS extractor over every file at or under `roots` (any mix of
    /// files and folders; overlaps are served once), decoding the archive stream a
    /// single time (see [`super::extract`]): each solid group, folder, or stream
    /// decodes once, through its last wanted member, in ARCHIVE order, and the
    /// decode stops after the last one. Yields each FILE member; the directory
    /// structure and the links are NOT yielded, the caller creates them from the
    /// tree ([`Self::link_target`]).
    ///
    /// The set of wanted files (with their tree sizes, so they match the copy
    /// scan totals, and their tree dates) is computed here from the parsed tree,
    /// then handed to the format's producer. Meant for SEQUENTIAL formats
    /// (compressed tar, 7z, cab, RAR); a random-access store yields an empty
    /// stream (the planner never routes those here).
    ///
    /// Every member has an exact length: a file the tree can't size (a RAR entry
    /// of unknown size: `Unsupported`; a tar's member without
    /// contents to give: `Corrupt`) refuses the whole request, ❌ never skipped,
    /// because a one-pass write declares each member's length up front. Read such
    /// a file alone through [`open_read`](Self::open_read), which declares it
    /// unknown.
    pub fn open_members_extract(
        &self,
        roots: &[&str],
        source: Arc<dyn ArchiveByteSource>,
        password: Option<&str>,
        runtime: &Runtime,
    ) -> SubtreeExtractReader {
        let mut wanted: HashMap<String, SubtreeMember> = HashMap::new();
        for root in roots {
            for (path, node) in self.files_under(normalize_lookup(root)) {
                // A link has no bytes to yield ([`Self::link_target`]).
                if node.is_symlink {
                    continue;
                }
                let Some(size) = self.store.declared_length(node.size) else {
                    return SubtreeExtractReader::failed(self.store.unsized_member_error(path));
                };
                wanted
                    .entry(path.to_string())
                    .or_insert_with(|| self.member(path, node, size));
            }
        }
        self.store.spawn_subtree_extract(source, wanted, password, runtime)
    }

    /// The one-pass member for the file `node` at `path`, of exact length `size`:
    /// its tree size (so it matches the copy scan totals), date, mode, and xattrs.
    fn member(&self, path: &str, node: &NodeFacts, size: u64) -> SubtreeMember {
        SubtreeMember {
            inner_path: path.to_string(),
            size,
            modified: node.modified,
            mode: node.mode,
            // A sequential format reads its sidecars during the parse, so a
            // member's xattrs are already in hand; nothing to read mid-decode.
            xattrs: self.held_xattrs.get(path).cloned().unwrap_or_default(),
        }
    }
}

/// Trims leading/trailing slashes so a caller's inner path (which may arrive as
/// `/foo/` or `foo`) matches the stored keys (no surrounding slashes; root is
/// `""`).
fn normalize_lookup(inner_path: &str) -> &str {
    inner_path.trim_matches('/')
}

/// Sanitizes and classifies each parsed entry (format-neutrally), then hands the
/// accepted seeds to [`build_tree`]. Stashes each readable file's per-format read
/// handle (pruned to the entries that end up as real file nodes) and records
/// quarantined names. Generic over the handle type `H`, so every format shares
/// the Zip Slip defense, the synthetic-tree logic, and the DoS caps.
///
/// Sidecars (`layout`) pair AFTER the sanitizer, so a pairing only ever names an
/// accepted path, and never become nodes: listing, the copy scan, and the walk
/// never see one (`crate::apple_double`).
pub(super) fn build_index<H>(
    entries: Vec<(RawEntry, H)>,
    layout: SidecarLayout,
) -> Result<BuiltIndex<H>, ArchiveError> {
    build_index_within(entries, layout, TreeLimits::READER)
}

/// [`build_index`] under `limits`: a parse's own, or a check's (`fits.rs`).
pub(super) fn build_index_within<H>(
    entries: Vec<(RawEntry, H)>,
    layout: SidecarLayout,
    limits: TreeLimits,
) -> Result<BuiltIndex<H>, ArchiveError> {
    let mut quarantined: Vec<(String, QuarantineReason)> = Vec::new();
    let mut unlisted = UnlistedFiles::default();
    let mut has_encrypted = false;

    // Pass 1: sanitize every name once and say what it is.
    let mut names = PathBudget::new(limits.path_bytes);
    let mut accepted: Vec<(Arc<str>, EntryRole, RawEntry, H)> = Vec::with_capacity(entries.len());
    for (mut raw, handle) in entries {
        has_encrypted |= raw.encrypted;
        // Taken, so the raw name goes once it's sanitized.
        let name = std::mem::take(&mut raw.name);
        names.take(name.len())?;
        match sanitize_entry_name(&name) {
            SanitizedName::Quarantined(reason) => {
                if !raw.is_dir {
                    unlisted.note(&name);
                }
                quarantined.push((held_name(&name).to_string(), reason));
            }
            SanitizedName::Accepted(path) => {
                let role = sidecars::entry_role(&path, &raw, layout);
                accepted.push((Arc::from(path), role, raw, handle));
            }
        }
    }

    // A `._name` pairs only when `name` is there; otherwise it's the only copy
    // of what it holds.
    let present = sidecars::present_siblings(accepted.iter().map(|(path, role, _, _)| (&**path, role)));

    // Pass 2, in archive order: the tree's collisions are first-writer-wins.
    let mut seeds: Vec<NodeSeed> = Vec::with_capacity(accepted.len());
    let mut files: HashMap<Arc<str>, H> = HashMap::new();
    let mut sidecar_handles: HashMap<Arc<str>, H> = HashMap::new();
    let mut lazy_sidecars: HashMap<String, LazySidecar> = HashMap::new();
    let mut held = HeldXattrs::default();
    let mut link_targets: HashMap<Arc<str>, LinkTarget> = HashMap::new();
    for (path, role, raw, handle) in accepted {
        match role {
            EntryRole::MacosxSidecar(target) => {
                // Later duplicate wins, like a file's.
                lazy_sidecars.insert(
                    target,
                    LazySidecar {
                        key: path.clone(),
                        size: raw.size.unwrap_or(0),
                    },
                );
                sidecar_handles.insert(path, handle);
            }
            EntryRole::MacosxOther => {
                if !raw.is_dir && !apple_double::is_macos_metadata(&path) {
                    unlisted.note(&path);
                }
            }
            EntryRole::SiblingCandidate(target) if present.contains(&target) => match raw.sidecar_xattrs {
                Some(xattrs) => held.add(&target, xattrs),
                None => log::warn!(
                    target: "archive",
                    "Skipped the {}-byte sidecar {}: past the cap, so its item lands without its xattrs",
                    raw.size.unwrap_or(0),
                    LogPrivate::file_path(&*path)
                ),
            },
            EntryRole::Item | EntryRole::SiblingCandidate(_) => {
                held.add(&path, raw.xattrs);
                seeds.push(NodeSeed {
                    path: path.clone(),
                    facts: NodeFacts {
                        is_dir: raw.is_dir,
                        is_symlink: raw.link.is_some(),
                        size: if raw.is_dir { None } else { raw.size },
                        compressed_size: if raw.is_dir { None } else { Some(raw.compressed_size) },
                        modified: raw.modified,
                        encrypted: raw.encrypted,
                        mode: raw.mode,
                    },
                });
                if !raw.is_dir {
                    // Later duplicate wins (some archives carry repeat names), and a
                    // file takes an earlier link's target with it.
                    match raw.link {
                        Some(target) => link_targets.insert(path.clone(), target),
                        None => link_targets.remove(&path),
                    };
                    files.insert(path, handle);
                }
            }
        }
    }

    let (nodes, children) = build_tree(seeds, limits.nodes, PathBudget::new(limits.path_bytes), &mut unlisted)?;
    // A file the tree dropped (shadowed by a directory, or blocked by a file
    // ancestor) must not stay readable via `open_read`: keep a handle only for
    // paths that ended up as real file nodes.
    files.retain(|path, _| nodes.get(path).is_some_and(|node| !node.is_dir));
    link_targets.retain(|path, _| nodes.get(path).is_some_and(|node| node.is_symlink));
    // A sidecar matters only beside an item the tree holds.
    lazy_sidecars.retain(|target, _| nodes.contains_key(target.as_str()));
    for sidecar in lazy_sidecars.values() {
        if let Some(handle) = sidecar_handles.remove(&sidecar.key) {
            files.insert(sidecar.key.clone(), handle);
        }
    }
    let mut held_xattrs = held.into_by_path();
    held_xattrs.retain(|path, _| nodes.contains_key(path.as_str()));
    Ok(BuiltIndex {
        nodes,
        children,
        quarantined,
        unlisted_files: unlisted.count(),
        has_encrypted,
        files,
        held_xattrs,
        lazy_sidecars,
        link_targets,
    })
}

/// The built tree: every node by inner path (files and dirs, the root `""`
/// included), plus each directory's child paths, pre-sorted directories-first
/// then by case-insensitive name.
type BuiltTree = (HashMap<Arc<str>, NodeFacts>, HashMap<Arc<str>, Vec<Arc<str>>>);

/// Builds the directory tree from accepted entry seeds. Pure — no I/O — so the
/// synthetic-dir logic (implied ancestors, explicit-vs-implied, collisions) is
/// unit-tested directly. `TooManyItems` past `max_nodes` nodes, `PathsTooLong`
/// past `paths`. Notes each file that got no node in `unlisted`.
fn build_tree(
    seeds: Vec<NodeSeed>,
    max_nodes: usize,
    mut paths: PathBudget,
    unlisted: &mut UnlistedFiles,
) -> Result<BuiltTree, ArchiveError> {
    let mut tree = Tree::default();
    tree.nodes.insert(Arc::from(""), NodeFacts::dir(None));

    for seed in seeds {
        let held = tree.path_bytes;
        tree.place(seed, unlisted);

        // Backstops against the many-entries amplification axis: refuse an
        // oversized tree rather than risk an OOM. One seed adds at most
        // MAX_COMPONENT_DEPTH nodes, each path within MAX_ENTRY_PATH_BYTES, so we
        // overshoot a cap by a bounded margin before catching it here.
        if tree.nodes.len() > max_nodes {
            return Err(ArchiveError::TooManyItems { max: max_nodes });
        }
        paths.take(tree.path_bytes - held)?;
    }

    tree.sort_children();
    Ok((tree.nodes, tree.children))
}

/// A directory tree being built. Every path in it is one shared string.
// DEFAULT-OK: an empty tree, which `build_tree` gives its root.
#[derive(Default)]
struct Tree {
    nodes: HashMap<Arc<str>, NodeFacts>,
    children: HashMap<Arc<str>, Vec<Arc<str>>>,
    /// The length of every node's path, summed.
    path_bytes: usize,
}

impl Tree {
    /// Places one entry and the ancestors its path implies, or notes a file with no place left
    /// in `unlisted`.
    fn place(&mut self, seed: NodeSeed, unlisted: &mut UnlistedFiles) {
        // Path collisions are resolved first-writer-wins. If an ancestor path is
        // already a FILE, this entry can't be placed under it — drop it rather
        // than leaving it as an unreachable orphan.
        if !self.ensure_ancestors(&seed.path) {
            if !seed.facts.is_dir {
                unlisted.note(&seed.path);
            }
            return;
        }
        if seed.facts.is_dir {
            // Create the dir, or upgrade an implied one with its real mtime. If a
            // file already holds this exact path, `upsert_dir` returns false and
            // the file wins — drop the dir entry.
            self.upsert_dir(&seed.path, seed.facts.modified);
            return;
        }
        match self.nodes.get_mut(&seed.path) {
            // Yield to an existing directory at this path (the directory, with
            // children, wins).
            Some(node) if node.is_dir => unlisted.note(&seed.path),
            // An earlier file of the same name: the later duplicate wins.
            Some(node) => *node = seed.facts,
            None => self.insert(seed.path, seed.facts),
        }
    }

    /// Ensures every ancestor directory of `path` exists as a synthetic dir node,
    /// shallowest-first, so a parent is always created before its child. Returns
    /// `false` if an ancestor path is already occupied by a FILE (so `path` can't
    /// be placed under it); the caller drops the entry.
    fn ensure_ancestors(&mut self, path: &str) -> bool {
        path.match_indices('/')
            .all(|(end, _)| self.upsert_dir(&path[..end], None))
    }

    /// Inserts a directory node at `dir_path` (creating it if absent) and links it
    /// into its parent. If it already exists as a synthetic dir and `modified` is
    /// `Some` (an explicit entry), upgrades its timestamp. Returns `false` if a FILE
    /// already holds this exact path (first-writer-wins: the file keeps it).
    fn upsert_dir(&mut self, dir_path: &str, modified: Option<i64>) -> bool {
        match self.nodes.get_mut(dir_path) {
            Some(node) if node.is_dir => {
                // Existing dir: let an explicit entry fill in the real mtime.
                if node.modified.is_none() {
                    node.modified = modified;
                }
                true
            }
            Some(_) => false, // a file already claimed this path
            None => {
                self.insert(Arc::from(dir_path), NodeFacts::dir(modified));
                true
            }
        }
    }

    /// Adds a node at a path the tree doesn't hold yet, and links it into its
    /// parent, whose node is already there.
    fn insert(&mut self, path: Arc<str>, facts: NodeFacts) {
        self.path_bytes += path.len();
        let parent = parent_path(&path);
        match self.children.get_mut(parent) {
            Some(siblings) => siblings.push(Arc::clone(&path)),
            None => {
                let parent = match self.nodes.get_key_value(parent) {
                    Some((shared, _)) => Arc::clone(shared),
                    None => Arc::from(parent),
                };
                self.children.insert(parent, vec![Arc::clone(&path)]);
            }
        }
        self.nodes.insert(path, facts);
    }

    /// Sorts every directory's children: directories first, then case-insensitive
    /// by name. Deterministic output for a stable listing.
    fn sort_children(&mut self) {
        let nodes = &self.nodes;
        for paths in self.children.values_mut() {
            paths.sort_by(|a, b| {
                let (na, nb) = (leaf_name(a), leaf_name(b));
                nodes[b]
                    .is_dir
                    .cmp(&nodes[a].is_dir)
                    .then_with(|| na.to_lowercase().cmp(&nb.to_lowercase()))
                    .then_with(|| na.cmp(nb))
            });
        }
    }
}

/// The final path component of an inner path.
fn leaf_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The parent directory of an inner path (`""` for a top-level entry).
fn parent_path(path: &str) -> &str {
    match path.rfind('/') {
        Some(idx) => &path[..idx],
        None => "",
    }
}

#[cfg(test)]
#[path = "index_test.rs"]
mod tests;
