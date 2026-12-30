//! The parsed archive index: a synthetic directory tree plus the query surface
//! the volume layer reads. Format-agnostic — zip, tar, 7z, LZH, a cabinet, RAR,
//! a disk image, a package, and a single compressed file all feed the same tree.
//!
//! Each format's `parse` (in [`super::zip`] / [`super::tar`] / [`super::sevenz`])
//! produces a `Vec<(RawEntry, H)>` — a format-neutral [`RawEntry`] (the parser
//! contract in [`super::raw`]) plus a per-format read handle `H`. [`build_index`]
//! then does the format-independent work over any `H`:
//!
//! 1. sanitize each name (Zip Slip defense, see [`super::name`]), and
//! 2. `build_tree` (`index/tree.rs`) synthesizes the directory hierarchy from the entry path
//!    prefixes: most archives carry no directory entries, so `a/b/c.txt` implies `a/` and `a/b/`.
//!
//! The pruned handle map is wrapped into an [`EntryStore`] variant (`index/entry_store.rs`), the one place
//! that dispatches per format: [`ArchiveIndex::open_read`] opens a streaming
//! reader through it, and [`ArchiveIndex::open_members_extract`] picks the
//! format's one-pass producer for [`super::extract`]'s channel.

use std::collections::HashMap;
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
            ends_early: false,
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
    /// Whether more entries may have followed the last one ([`Self::ends_early`]).
    ends_early: bool,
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

mod disk_images;
mod entry_store;
mod tree;
mod zip_entries;

pub(super) use entry_store::EntryStore;
pub(crate) use entry_store::StreamPosition;
pub use tree::ArchiveNode;
use tree::{NodeFacts, NodeSeed, build_tree};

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
            ArchiveFormat::Zip | ArchiveFormat::Ooxml => Self::from_zip(super::zip::parse(source.as_ref())?),
            ArchiveFormat::Tar(codec) => {
                let (entries, ends_early) = super::tar::parse(source, codec)?;
                Ok(build_index(entries, SidecarLayout::Siblings)?
                    .into_index(|members| EntryStore::Tar(super::tar::TarStore::new(codec, members)))
                    .ending_early(ends_early))
            }
            ArchiveFormat::SevenZ => {
                let (entries, meta) = super::sevenz::parse(source, password)?;
                Ok(build_index(entries, SidecarLayout::None)?
                    .into_index(|members| EntryStore::SevenZ(super::sevenz::SevenZStore::new(meta, members))))
            }
            ArchiveFormat::Lha => {
                let (entries, ends_early) = super::lha::parse(source.as_ref())?;
                Ok(build_index(entries, SidecarLayout::None)?
                    .into_index(|members| EntryStore::Lha(super::lha::LhaStore::new(members)))
                    .ending_early(ends_early))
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
            ArchiveFormat::DiskImage(_) => Self::from_disk_image(source),
            ArchiveFormat::Pkg => {
                let (entries, contents) = super::pkg::parse(&source)?;
                Ok(build_index(entries, SidecarLayout::Siblings)?
                    .into_index(|members| EntryStore::Pkg(super::pkg::PkgStore::new(contents, members))))
            }
            // A multi-volume set's later parts are named after the first.
            ArchiveFormat::Rar => Self::from_rar(super::rar::parse(source.as_ref(), archive_name, password)?),
        }
    }

    /// The tree over a zip parse, or over what's left of one.
    pub(super) fn from_zip(entries: Vec<(RawEntry, super::zip::ZipHandle)>) -> Result<Self, ArchiveError> {
        Ok(build_index(entries, SidecarLayout::MacosxFolder)?.into_index(EntryStore::Zip))
    }

    /// The tree over a RAR parse (no AppleDouble convention, like 7z), apart so a
    /// test can parse in a fixed zone (`rar::parse_in`: RAR 4 times are wall clocks).
    pub(super) fn from_rar((entries, parsed): super::rar::Parsed) -> Result<Self, ArchiveError> {
        let ends_early = parsed.ends_early();
        Ok(build_index(entries, SidecarLayout::None)?
            .into_index(|files| EntryStore::Rar(super::rar::RarStore::new(parsed, files)))
            .ending_early(ends_early))
    }

    fn ending_early(self, ends_early: bool) -> Self {
        Self { ends_early, ..self }
    }

    /// Whether the archive stops before its end, so entries may have followed the last one: a
    /// download that was cut off. Only the formats whose entries come one after another list
    /// anything then (tar, RAR, LZH). A zip, a 7z, and a cab say up front, or at the end, what they
    /// hold, and don't open.
    pub fn ends_early(&self) -> bool {
        self.ends_early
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
            | EntryStore::Cab(_)
            | EntryStore::DiskImage(_)
            | EntryStore::Pkg(_) => &[],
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

    /// The checksum a zip records for the content of the file at `inner_path`. `None` for
    /// an encrypted one, whose checksum a zip may leave out (WinZip AE-2), for what
    /// isn't a file, and for every other format.
    pub fn zip_crc32(&self, inner_path: &str) -> Option<u32> {
        let key = normalize_lookup(inner_path);
        let node = self.nodes.get(key)?;
        match &self.store {
            EntryStore::Zip(files) if !node.is_dir && !node.is_symlink && !node.encrypted => {
                files.get(key).map(super::zip::ZipHandle::crc32)
            }
            _ => None,
        }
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
        match &self.store {
            // Which ones carry any would take a read each to know.
            EntryStore::DiskImage(store) => store.holds(key),
            _ => self.held_xattrs.contains_key(key) || self.lazy_sidecars.contains_key(key),
        }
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
        if let EntryStore::DiskImage(store) = &self.store {
            return store.xattrs(key, source, runtime).await.unwrap_or_else(|e| {
                log::warn!(target: "archive", "Couldn't read the attributes of {}: {}", LogPrivate::path(key), LogError(&e));
                Vec::new()
            });
        }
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
        let mut xattrs = match &self.store {
            EntryStore::DiskImage(store) => store.xattrs(key, Arc::clone(&source), runtime).await.ok()?,
            _ => self.held_xattrs.get(key).cloned().unwrap_or_default(),
        };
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
    #[cfg(test)]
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
    build_index_from(entries, layout, limits, sanitize_entry_name)
}

/// [`build_index_within`], with the format's own `sanitize`: the one choke point every
/// name passes, ❌ never skipped.
fn build_index_from<H>(
    entries: Vec<(RawEntry, H)>,
    layout: SidecarLayout,
    limits: TreeLimits,
    sanitize: fn(&str) -> SanitizedName,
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
        match sanitize(&name) {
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
