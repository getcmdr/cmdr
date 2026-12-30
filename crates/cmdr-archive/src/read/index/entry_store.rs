//! [`EntryStore`]: the ONE per-format dispatcher over the read handles behind the tree. It opens one
//! entry, says where a file comes in a one-pass extract, and starts that extract's producer.

use std::collections::HashMap;
use std::sync::Arc;

use cmdr_fs::rt::Runtime;

use super::super::error::ArchiveError;
use super::super::extract::{SubtreeExtractReader, SubtreeMember};
#[cfg(doc)]
use super::super::link_target::LinkTarget;
use super::super::reader::ArchiveEntryReader;
use super::super::source::ArchiveByteSource;
#[cfg(doc)]
use super::ArchiveIndex;

/// Where a file comes in a one-pass extract's decode, comparable only within
/// one call of [`ArchiveIndex::stream_positions`]: the lower comes first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct StreamPosition(u64, u64);

/// The per-format read handles, keyed by sanitized inner path. Each variant
/// knows how to open a streaming reader for one entry; [`Self::open_read`]
/// dispatches. The zip store IS the rc-zip entry map; tar and 7z carry their own
/// location/metadata handles plus the format state their reader needs.
pub(in crate::read) enum EntryStore {
    Zip(HashMap<Arc<str>, super::super::zip::ZipHandle>),
    Tar(super::super::tar::TarStore),
    SevenZ(super::super::sevenz::SevenZStore),
    Compressed(super::super::compressed::CompressedStore),
    Lha(super::super::lha::LhaStore),
    Cab(super::super::cab::CabStore),
    Rar(super::super::rar::RarStore),
    DiskImage(super::super::disk_image::DiskImageStore),
    Pkg(super::super::pkg::PkgStore),
}

impl EntryStore {
    /// The length a read of a file whose tree size is `size` declares: the size
    /// itself wherever the archive records it exactly, which is every format but
    /// a single compressed file whose header records none or only a first frame's,
    /// and a RAR entry whose header says its size is unknown (`None`: read to the
    /// stream's end), or a tar's member without contents to give (its read fails, `tar_member::Unreadable`).
    pub(super) fn declared_length(&self, size: Option<u64>) -> Option<u64> {
        match self {
            EntryStore::Compressed(store) => store.declared_length(size),
            // The tree holds `None` only for an entry of unknown size, and for a
            // tar's member without contents to give.
            EntryStore::Rar(_) | EntryStore::Tar(_) => size,
            // `None` for a file the reader can't make sense of, whose read then says why.
            EntryStore::DiskImage(_) => size,
            EntryStore::Zip(_)
            | EntryStore::SevenZ(_)
            | EntryStore::Lha(_)
            | EntryStore::Cab(_)
            | EntryStore::Pkg(_) => Some(size.unwrap_or(0)),
        }
    }

    /// Where each of the normalized `files` (path and size) comes in a one-pass
    /// extract over all of them (see [`ArchiveIndex::stream_positions`]). `None`
    /// for a store with no one-pass producer (zip, LHA, a single compressed file)
    /// and for a path the store doesn't hold.
    pub(super) fn stream_positions(&self, files: &[(&str, u64)]) -> Vec<Option<StreamPosition>> {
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
            EntryStore::Pkg(store) => {
                each(&|inner| store.stream_position(inner).map(|(part, at)| StreamPosition(part, at)))
            }
            EntryStore::Zip(_) | EntryStore::Compressed(_) | EntryStore::Lha(_) | EntryStore::DiskImage(_) => {
                vec![None; files.len()]
            }
        }
    }

    /// Why a one-pass extract can't take the file at `inner`, which has no
    /// [declared length](Self::declared_length).
    pub(super) fn unsized_member_error(&self, inner: &str) -> ArchiveError {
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
    pub(in crate::read) fn open_read(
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
                super::super::zip::open_read(handle, source, password.map(str::as_bytes), runtime)
            }
            EntryStore::Tar(store) => store.open_read(inner, length.unwrap_or(0), source, runtime),
            EntryStore::SevenZ(store) => store.open_read(inner, length.unwrap_or(0), source, password, runtime),
            EntryStore::Compressed(store) => store.open_read(inner, length, source, runtime),
            EntryStore::Lha(store) => store.open_read(inner, length.unwrap_or(0), source, runtime),
            EntryStore::Cab(store) => store.open_read(inner, length.unwrap_or(0), source, runtime),
            EntryStore::Rar(store) => store.open_read(inner, length, source, password, runtime),
            EntryStore::DiskImage(store) => store.open_read(inner, length, source, runtime),
            EntryStore::Pkg(store) => store.open_read(inner, source, runtime),
        }
    }

    /// Opens the data of the link at `inner`, which is its target: a zip's or a RAR 4's
    /// ([`LinkTarget::InData`]). A 7z's are read together ([`super::super::links`]).
    pub(in crate::read) fn open_link_data(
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
    /// tree describes) in archive order (see [`super::super::extract`]).
    ///
    /// Only sequential formats have a producer; a random-access store (zip, plain
    /// tar) yields nothing — the copy planner never routes those here (it gates on
    /// [`Volume::extraction_is_sequential`](cmdr_fs::volume::Volume::extraction_is_sequential)),
    /// so an empty stream is the correct defensive fallback. The producer runs on
    /// `runtime`'s blocking pool, detached: it ends when the reader drops.
    pub(in crate::read) fn spawn_subtree_extract(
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
                drop(runtime.spawn_blocking(move || super::super::cab::stream_subtree(source, job, &sink)));
            }
            EntryStore::Rar(store) => store.spawn_subtree_extract(source, wanted, password, sink, runtime),
            EntryStore::Pkg(store) => {
                let job = store.subtree_job(wanted);
                drop(runtime.spawn_blocking(move || super::super::pkg::stream_subtree(&source, job, &sink)));
            }
            // Random-access, or a single compressed file (one member, whose
            // per-entry read is already the one pass): no one-pass producer.
            // Dropping `sink` closes the channel, so the reader yields no members.
            EntryStore::Zip(_) | EntryStore::Lha(_) | EntryStore::Compressed(_) | EntryStore::DiskImage(_) => {
                drop(sink)
            }
        }
        reader
    }
}
