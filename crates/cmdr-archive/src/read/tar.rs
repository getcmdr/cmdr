//! The tar format (plain and compressed): one sequential scan to index, then
//! streaming per-entry extract.
//!
//! Tar has NO central directory, so the index is built by ONE forward scan of
//! the (decompressed) stream, reading each 512-byte header and skipping the data
//! between them. That scan reuses the shared Zip Slip sanitizer and synthetic
//! tree ([`super::index`]) — the safety story is format-independent.
//!
//! Access class ([`super::format::ArchiveFormat::is_sequential`]):
//!
//! - A **plain `.tar`** is random-access: each member's data lives at a known
//!   byte offset, so [`open_read`](TarStore::open_read) seeks and streams the
//!   member's exact bytes. No decompression, O(1) open.
//! - A **compressed tar** (`.tar.gz`/`.xz`/`.bz2`/`.zst`) wraps the whole tar in
//!   one sequential codec stream with no random access. A single-entry extract
//!   prefix-decodes from the start to the target member (honest O(prefix) cost);
//!   a whole-subtree extract uses [`stream_pass`] for ONE pass (the O(n²) trap —
//!   see [`super::index`]), plus one for each further name of a big hard-linked
//!   file ([`super::tar_links::passes`]).

use std::borrow::Cow;
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::Read;
use std::ops::ControlFlow;
use std::sync::Arc;

use cmdr_fs::metadata::Xattr;
use cmdr_fs::rt::Runtime;

use super::error::ArchiveError;
use super::extract::{Delivery, SubtreeMember, SubtreeTx};
use super::format::TarCodec;
use super::links::LinkTarget;
use super::name::MAX_ENTRY_PATH_BYTES;
use super::name_decode::{UndecodedName, decode_names};
use super::raw::{MAX_PATH_BYTES, MAX_TREE_NODES, PathBudget, RawEntry, XattrBudget};
use super::reader::{ArchiveEntryReader, CHUNK_SIZE, ChunkTx, discard, pump_chunks, pump_read};
use super::source::{ArchiveByteSource, SourceRangeReader};
use super::tar_input::{Member, TarInput, open_archive};
use super::tar_links::{self, HardLink, Pass, WantedFile, passes};
use super::tar_pax::PaxRecords;
use super::tar_sparse::{SegmentBudget, SparseMap, unpacked};
use crate::apple_double;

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
    sparse: Option<Arc<SparseMap>>,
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

/// The kind of an entry that holds the archive's label (`tar -V`).
const GNU_VOLUME_LABEL: u8 = b'V';
/// The kind of a file's rest in a later volume (`tar -M`).
const GNU_CONTINUED: u8 = b'M';

impl From<Unreadable> for ArchiveError {
    fn from(why: Unreadable) -> Self {
        let what = match why {
            Unreadable::LeadsNowhere => "a hard link whose target isn't an earlier file of the archive",
            Unreadable::DamagedMap => "a sparse file whose map of what goes where doesn't add up",
            Unreadable::Continued => "a file that starts in another volume of the archive",
            Unreadable::DamagedRecords => "a pax header holds a record that can't be read",
        };
        ArchiveError::Corrupt(what.to_string())
    }
}

/// The maps of a one-pass extract's sparse files, by data offset.
type SparseMaps = HashMap<u64, Arc<SparseMap>>;

/// The record that names a sparse file, whose `path` may be a made-up one
/// (`d/GNUSparseFile.1234/name`) for tools that don't know sparse files.
const SPARSE_NAME: &str = "GNU.sparse.name";

/// The tar entry store: the outer codec plus each file's read handle.
pub(super) struct TarStore {
    codec: TarCodec,
    members: HashMap<Arc<str>, TarMember>,
}

impl TarStore {
    pub(super) fn new(codec: TarCodec, members: HashMap<Arc<str>, TarMember>) -> Self {
        Self { codec, members }
    }

    /// Where each of `files` (path and size) comes in a one-pass extract over
    /// all of them, `None` for one that has no data here.
    pub(super) fn stream_positions(&self, files: &[(&str, u64)]) -> Vec<Option<u64>> {
        let mut by_path: Vec<usize> = (0..files.len()).collect();
        by_path.sort_by_key(|at| files[*at].0);
        let wanted = by_path.into_iter().filter_map(|at| {
            let (path, size) = files[at];
            Some(WantedFile {
                data_offset: self.members.get(path)?.data.as_ref().ok()?.offset,
                size,
                file: at,
            })
        });
        let mut positions = vec![None; files.len()];
        let in_order = passes(wanted).into_iter().flat_map(Pass::into_values).flatten();
        for (position, at) in in_order.enumerate() {
            positions[at] = u64::try_from(position).ok();
        }
        positions
    }

    /// Where the data of `inner` is, or why it has none.
    pub(super) fn data(&self, inner: &str) -> Result<&Stored, ArchiveError> {
        let member = self
            .members
            .get(inner)
            .ok_or_else(|| ArchiveError::NotFound(inner.to_string()))?;
        member.data.as_ref().map_err(|why| ArchiveError::from(*why))
    }

    /// The one-pass producer for `wanted` (sanitized path → member), each matched
    /// to the member the tree kept for its path by its data offset, run on
    /// `runtime`'s blocking pool. Detached: it ends when the consumer drops.
    pub(super) fn spawn_subtree_extract(
        &self,
        source: Arc<dyn ArchiveByteSource>,
        wanted: HashMap<String, SubtreeMember>,
        tx: SubtreeTx,
        runtime: &Runtime,
    ) {
        let codec = self.codec;
        let mut members: Vec<SubtreeMember> = wanted.into_values().collect();
        // The order `stream_positions` promises for names of one file.
        members.sort_by(|a, b| a.inner_path.cmp(&b.inner_path));
        let mut maps: SparseMaps = HashMap::new();
        let wanted: Result<Vec<WantedFile<SubtreeMember>>, ArchiveError> = members
            .into_iter()
            .map(|member| {
                let data = self.data(&member.inner_path)?;
                if let Some(map) = &data.sparse {
                    maps.insert(data.offset, Arc::clone(map));
                }
                Ok(WantedFile {
                    data_offset: data.offset,
                    size: member.size,
                    file: member,
                })
            })
            .collect();
        drop(runtime.spawn_blocking(move || match wanted {
            Ok(wanted) => {
                for pass in passes(wanted) {
                    if stream_pass(&source, codec, pass, &maps, &tx).is_break() {
                        return;
                    }
                }
            }
            Err(err) => tx.send_err(err),
        }));
    }

    /// Opens a streaming reader for the file at `inner`. Plain tar reads the
    /// member's byte range directly; a compressed tar prefix-decodes to it.
    /// `total` is the tree's uncompressed size (equals the member size), passed in
    /// so the read stream reports a uniform total.
    pub(super) fn open_read(
        &self,
        inner: &str,
        total: u64,
        source: Arc<dyn ArchiveByteSource>,
        runtime: &Runtime,
    ) -> Result<ArchiveEntryReader, ArchiveError> {
        let data = self.data(inner)?.clone();
        match self.codec {
            TarCodec::Plain => Ok(ArchiveEntryReader::spawn_with(runtime, Some(total), move |tx| {
                let stored = data.sparse.as_ref().map_or(total, |map| map.stored());
                let range = SourceRangeReader::new(source, data.offset, stored);
                pump_read(unpacked(range, data.sparse), &tx, Some(total), ArchiveError::from);
            })),
            codec => {
                let target = inner.to_string();
                Ok(ArchiveEntryReader::spawn_with(runtime, Some(total), move |tx| {
                    stream_compressed_member(source, codec, &target, data, total, &tx);
                }))
            }
        }
    }
}

/// Parses a tar (decompressing the outer codec on the fly) into the
/// format-neutral entry list. ONE forward scan: read each header, record the
/// member, skip its data. Bounded memory — data is never buffered, only headers
/// and metadata records, each through a limit ([`super::tar_input`]).
pub(super) fn parse(
    source: Arc<dyn ArchiveByteSource>,
    codec: TarCodec,
) -> Result<Vec<(RawEntry, TarMember)>, ArchiveError> {
    let (mut archive, input) = open_archive(source, codec)?;
    let mut out: Vec<(RawEntry, TarMember)> = Vec::new();
    let mut paths = PathBudget::new(MAX_PATH_BYTES);
    let mut xattr_budget = XattrBudget::for_archive();
    let mut undecoded: Vec<UndecodedName> = Vec::new();
    let mut links: Vec<HardLink> = Vec::new();
    let mut segments = SegmentBudget::for_archive();

    let mut entries = archive.entries().map_err(|err| input.faults.classify(err))?;
    while let Some(member) = input.next_member(&mut entries) {
        let Member {
            mut entry,
            records,
            sparse,
        } = member?;
        let entry_type = entry.header().entry_type();

        // pax/GNU extension headers are metadata the `tar` crate folds into the
        // real entry; if one leaks through as its own entry type (a global pax
        // header does), skip it: it has no browsable content. Nor does a label.
        if entry_type.is_pax_global_extensions()
            || entry_type.is_pax_local_extensions()
            || entry_type.is_gnu_longname()
            || entry_type.is_gnu_longlink()
            || entry_type.as_byte() == GNU_VOLUME_LABEL
        {
            continue;
        }

        let xattrs = pax_xattrs(&records, &mut xattr_budget);
        let stored_size = entry.size();
        let header = entry.header();

        // The stand-in for a name that isn't UTF-8 keeps every ASCII byte in
        // place, which is all the trailing `/` and `._` checks below look at;
        // `decode_names` replaces it once the scan has seen every name.
        let path = records
            .get(SPARSE_NAME)
            .or(records.get("path"))
            .map_or_else(|| entry.path_bytes(), Cow::Borrowed);
        let name = if path.len() > MAX_ENTRY_PATH_BYTES {
            // The sanitizer quarantines it by its length: hold enough to be too
            // long, not the whole name, and leave it out of the encoding's vote.
            String::from_utf8_lossy(&path[..=MAX_ENTRY_PATH_BYTES]).into_owned()
        } else {
            String::from_utf8(path.into_owned()).unwrap_or_else(|err| {
                let stand_in = String::from_utf8_lossy(err.as_bytes()).into_owned();
                undecoded.push(UndecodedName {
                    entry: out.len(),
                    bytes: err.into_bytes(),
                });
                stand_in
            })
        };
        paths.take(name.len())?;
        let is_symlink = entry_type.is_symlink();
        let is_link = entry_type.is_hard_link();
        let named = |entry: &tar::Entry<'_, TarInput>| {
            records
                .get("linkpath")
                .map(<[u8]>::to_vec)
                .or_else(|| entry.link_name_bytes().map(Cow::into_owned))
        };
        // ❗ A damaged record may have been the target, so what the header's own field
        // says then is a guess, and cut off at 100 bytes.
        let link = is_symlink.then(|| match named(&entry) {
            Some(target) if !records.is_damaged() => LinkTarget::of_bytes(&target),
            _ => LinkTarget::Unreadable,
        });
        paths.take(link.as_ref().map_or(0, LinkTarget::held_bytes))?;
        if is_link {
            let link = HardLink::new(out.len(), named(&entry).as_deref());
            paths.take(link.target_len())?;
            links.push(link);
        }
        // A directory is signalled by the type flag or a trailing slash. A
        // link is never a dir. Everything else (regular, device, fifo) is a
        // browsable file: special files carry no data (size 0), and a hard link
        // gets its target's once the scan has seen every entry.
        let is_dir = !is_symlink && !is_link && (entry_type.is_dir() || name.ends_with('/'));
        let modified = header.mtime().ok().and_then(|m| i64::try_from(m).ok());
        // Every tar header carries a mode field; a header too damaged to parse
        // one answers `None` rather than a plausible default. Only the low nine
        // bits travel — setuid/setgid/sticky out of an untrusted archive are
        // never worth carrying.
        let mode = header.mode().ok().map(|m| m & 0o777).filter(|m| *m != 0);
        let offset = entry.raw_file_position();
        let map = match sparse {
            Some(headers) if !is_dir => Some(headers.read_map(stored_size, &mut entry, &mut segments)?.map(Arc::new)),
            _ => None,
        };
        let size = match &map {
            Some(Some(map)) => map.size(),
            _ if is_dir => 0,
            _ => stored_size,
        };
        let data = match map {
            _ if is_dir => Ok(None),
            _ if records.is_damaged() => Err(Unreadable::DamagedRecords),
            _ if entry_type.as_byte() == GNU_CONTINUED => Err(Unreadable::Continued),
            Some(None) => Err(Unreadable::DamagedMap),
            Some(map) => Ok(map),
            None => Ok(None),
        }
        .map(|sparse| Stored { offset, sparse });
        // A forward scan can't come back for a `._name`'s bytes, so a possible
        // sidecar is read as it passes; the index decides whether it pairs. A few KB
        // of metadata is never sparse.
        let is_whole = data.as_ref().is_ok_and(|data| data.sparse.is_none());
        let sidecar_xattrs =
            (!is_dir && !is_symlink && is_whole && apple_double::sibling_sidecar_target(&name).is_some())
                .then(|| sidecar_xattrs(&mut entry, size, &mut xattr_budget))
                .flatten();

        out.push((
            RawEntry {
                name,
                is_dir,
                link,
                size: data.is_ok().then_some(size),
                // Tar stores no compressed per-entry size; report what it holds.
                compressed_size: if is_dir { 0 } else { stored_size },
                modified,
                // Tar has no per-entry encryption.
                encrypted: false,
                mode,
                xattrs,
                sidecar_xattrs,
            },
            TarMember { data },
        ));

        // Bound the index the same way the tree builder bounds nodes: a tar with
        // a hostile number of members can't balloon memory before `build_tree`
        // catches it.
        if out.len() > MAX_TREE_NODES {
            return Err(ArchiveError::TooManyItems { max: MAX_TREE_NODES });
        }
    }

    tar_links::resolve(&mut out, &undecoded, &links, &mut xattr_budget);
    xattr_budget.log_dropped();
    // A name that is UTF-8 stays as it is, whatever else the archive holds.
    decode_names(&mut out, &undecoded)?;
    Ok(out)
}

/// The prefix bsdtar writes each raw xattr under in a pax record (it also writes
/// `LIBARCHIVE.xattr.*`, the same value base64-encoded, which this skips).
const PAX_XATTR_PREFIX: &str = "SCHILY.xattr.";

/// The xattrs `records` carry, filtered to names a file may take, each value
/// capped like a sidecar and all of them by `budget`.
fn pax_xattrs(records: &PaxRecords, budget: &mut XattrBudget) -> Vec<Xattr> {
    records
        .iter()
        .map_while(Result::ok)
        .filter_map(|(key, value)| {
            let name = std::str::from_utf8(key).ok()?.strip_prefix(PAX_XATTR_PREFIX)?;
            let kept = apple_double::admissible_xattr_name(name)
                && value.len() as u64 <= apple_double::MAX_SIDECAR_BYTES
                && budget.take(name.len(), value.len());
            kept.then(|| Xattr {
                // allowed-native-text: a PAX record's xattr key, not a path
                name: OsString::from(name),
                value: value.to_vec(),
            })
        })
        .collect()
}

/// The xattrs a possible sidecar spells, as many as `budget` takes, or `None`
/// past the size cap or on a read failure (the scan then moves on; the entry stays
/// an ordinary file if it doesn't pair).
fn sidecar_xattrs(entry: &mut impl Read, size: u64, budget: &mut XattrBudget) -> Option<Vec<Xattr>> {
    if size > apple_double::MAX_SIDECAR_BYTES {
        return None;
    }
    let mut bytes = Vec::with_capacity(usize::try_from(size).ok()?);
    entry.take(size).read_to_end(&mut bytes).ok()?;
    Some(budget.keep(apple_double::parse(&bytes)))
}

/// Prefix-decodes a compressed tar to the member `target` whose data is at `data`
/// in the decoded stream, and streams its bytes. O(prefix): everything
/// before the member is decompressed and discarded.
fn stream_compressed_member(
    source: Arc<dyn ArchiveByteSource>,
    codec: TarCodec,
    target: &str,
    data: Stored,
    total: u64,
    tx: &ChunkTx,
) {
    let walked = for_each_member(source, codec, |entry| {
        if entry.raw_file_position() != data.offset {
            return skip_unless_closed(entry, || tx.is_closed(), |err| tx.send_err(err));
        }
        pump_read(
            unpacked(entry, data.sparse.clone()),
            tx,
            Some(total),
            ArchiveError::from,
        );
        ControlFlow::Break(())
    });
    match walked {
        Ok(ControlFlow::Break(())) => {}
        Ok(ControlFlow::Continue(())) => tx.send_err(ArchiveError::NotFound(target.to_string())),
        Err(err) => tx.send_err(err),
    }
}

/// Opens the codec over `source` and hands every tar member to `visit`, in
/// stream order, until it breaks. `Ok(Break)` means `visit` stopped the walk,
/// `Ok(Continue)` that the stream ran out first; a decoder or header failure is
/// the `Err`, so both streaming readers report it the same way.
fn for_each_member(
    source: Arc<dyn ArchiveByteSource>,
    codec: TarCodec,
    mut visit: impl FnMut(&mut tar::Entry<'_, TarInput>) -> ControlFlow<()>,
) -> Result<ControlFlow<()>, ArchiveError> {
    let (mut archive, input) = open_archive(source, codec)?;
    let mut entries = archive.entries().map_err(|err| input.faults.classify(err))?;
    while let Some(member) = input.next_member(&mut entries) {
        if visit(&mut member?.entry).is_break() {
            return Ok(ControlFlow::Break(()));
        }
    }
    Ok(ControlFlow::Continue(()))
}

/// Reads a member nobody wants through the decoder ourselves, so the consumer
/// dropping mid-member stops the walk: the `tar` iterator's own skip would read
/// it all, and sending nothing, never notice. `Break` on a drop or a read
/// failure (which `fail` reports).
fn skip_unless_closed(
    entry: &mut impl Read,
    closed: impl Fn() -> bool,
    fail: impl FnOnce(ArchiveError),
) -> ControlFlow<()> {
    match discard(entry, closed) {
        Ok(true) => ControlFlow::Continue(()),
        Ok(false) => ControlFlow::Break(()),
        Err(err) => {
            fail(ArchiveError::from(err));
            ControlFlow::Break(())
        }
    }
}

/// One decode of a one-pass extract: streams every file in `wanted` (keyed by the
/// decoded-stream data offset of the member the tree kept for its path) in
/// archive order, a file wanted under several names once for each. Members not in
/// `wanted` are read through the one decoder and dropped (the honest single-pass
/// cost). Stops as soon as every wanted file has been delivered, so a subtree
/// near the front doesn't decode the whole tail.
///
/// `Break` once there's nobody left to serve: the consumer is gone, or it was
/// sent an error.
fn stream_pass(
    source: &Arc<dyn ArchiveByteSource>,
    codec: TarCodec,
    mut wanted: Pass<SubtreeMember>,
    maps: &SparseMaps,
    tx: &SubtreeTx,
) -> ControlFlow<()> {
    if wanted.is_empty() {
        return ControlFlow::Continue(());
    }
    let mut served = ControlFlow::Continue(());
    let walked = for_each_member(Arc::clone(source), codec, |entry| {
        // By offset, so a name stored twice serves the member the tree kept,
        // once. A quarantined entry is never wanted (it isn't in the tree).
        let offset = entry.raw_file_position();
        let map = maps.get(&offset).cloned();
        served = match wanted.remove(&offset) {
            // Not in the subtree: skip, still one forward pass, pulsing per
            // dropped chunk.
            None => skip_unless_closed(entry, || !tx.pulse(), |err| tx.send_err(err)),
            Some(names) => match <[SubtreeMember; 1]>::try_from(names) {
                Ok([member]) => stream_member(entry, map, member, wanted.is_empty(), tx),
                Err(names) => stream_repeated(unpacked(entry, map), names, tx),
            },
        };
        if wanted.is_empty() {
            return ControlFlow::Break(()); // whole pass delivered: don't decode the tail
        }
        served
    });
    if let Err(err) = walked {
        tx.send_err(err);
        return ControlFlow::Break(());
    }
    served
}

/// Streams `entry`'s data, with its holes back by `map`, as `member`. `is_last`
/// when nothing after it is wanted.
fn stream_member(
    entry: &mut impl Read,
    map: Option<Arc<SparseMap>>,
    member: SubtreeMember,
    is_last: bool,
    tx: &SubtreeTx,
) -> ControlFlow<()> {
    let size = member.size;
    if !tx.send_member(member) {
        return ControlFlow::Break(()); // consumer gone: stop decoding
    }
    if let Err(err) = pump_chunks(
        unpacked(&mut *entry, map),
        Some(size),
        |chunk| tx.send_chunk(chunk),
        ArchiveError::from,
    ) {
        tx.send_err(err);
        return ControlFlow::Break(());
    }
    match tx.delivery() {
        Delivery::Gone => ControlFlow::Break(()),
        // Nothing past it is wanted: stop here, rather than decode its rest.
        Delivery::Released if is_last => ControlFlow::Continue(()),
        // A compressed stream can't seek: decode its rest and drop it. The stored
        // rest: a hole costs nothing to pass over.
        Delivery::Released => skip_unless_closed(entry, || !tx.pulse(), |err| tx.send_err(err)),
        // A tar member carries no checksum of its own; the codec's frame
        // checks ran as its bytes decoded.
        Delivery::Whole => going(tx.send_end()),
    }
}

/// Sends `data` once as each of `names`, out of memory: `passes` puts
/// only files of up to `tar_links::MAX_REPEATED_BYTES` in one pass more than once.
fn stream_repeated(contents: impl Read, names: Vec<SubtreeMember>, tx: &SubtreeTx) -> ControlFlow<()> {
    let mut data: Vec<u8> = Vec::new();
    let size = names.first().map_or(0, |member| member.size);
    let read = contents.take(size).read_to_end(&mut data);
    for member in names {
        if !tx.send_member(member) {
            return ControlFlow::Break(());
        }
        // Said about the file it's a failure of, so after its header.
        if let Err(err) = read {
            tx.send_err(ArchiveError::from(err));
            return ControlFlow::Break(());
        }
        if !data.chunks(CHUNK_SIZE).all(|chunk| tx.send_chunk(chunk.to_vec())) && tx.is_closed() {
            return ControlFlow::Break(());
        }
        if tx.delivery() == Delivery::Whole && !tx.send_end() {
            return ControlFlow::Break(());
        }
    }
    ControlFlow::Continue(())
}

fn going(is_going: bool) -> ControlFlow<()> {
    if is_going {
        ControlFlow::Continue(())
    } else {
        ControlFlow::Break(())
    }
}

#[cfg(test)]
#[path = "tar_codecs_test.rs"]
mod tar_codecs_test;
