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
//!   a whole-subtree extract uses [`stream_subtree`]
//!   for ONE pass (the O(n²) trap — see [`super::index`]).

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{self, Read};
use std::ops::ControlFlow;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use cmdr_fs::metadata::Xattr;
use cmdr_fs::rt::Runtime;

use super::damage::{InputFaults, Tapped};
use super::error::ArchiveError;
use super::extract::{Delivery, SubtreeMember, SubtreeTx};
use super::format::{TarCodec, open_tar_decoder};
use super::name::MAX_ENTRY_PATH_BYTES;
use super::name_detect;
use super::name_encoding::ByteEncoding;
use super::raw::{MAX_PATH_BYTES, MAX_TREE_NODES, PathBudget, RawEntry, XattrBudget};
use super::reader::{ArchiveEntryReader, ChunkTx, discard, pump_chunks, pump_read};
use super::source::{ArchiveByteSource, SourceRangeReader, SourceReader};
use crate::apple_double;

/// One tar member's read handle: where its data lives.
pub(super) struct TarMember {
    /// Byte offset of the member's DATA. For a plain `.tar` this is a real file
    /// offset (used for the random-access read). For a compressed tar it's the
    /// offset in the DECOMPRESSED stream, which the prefix decode matches the
    /// member by: unique per member, so the later of two same-named members (the
    /// one the tree keeps) is the one served, where a name match finds the first.
    data_offset: u64,
}

/// The tar entry store: the outer codec plus each file's read handle.
pub(super) struct TarStore {
    codec: TarCodec,
    members: HashMap<Arc<str>, TarMember>,
}

impl TarStore {
    pub(super) fn new(codec: TarCodec, members: HashMap<Arc<str>, TarMember>) -> Self {
        Self { codec, members }
    }

    /// Where `inner`'s data starts in the (decompressed) stream: the order the
    /// one-pass producer yields members in.
    pub(super) fn stream_position(&self, inner: &str) -> Option<u64> {
        self.members.get(inner).map(|member| member.data_offset)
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
        let by_offset: Result<HashMap<u64, SubtreeMember>, ArchiveError> = wanted
            .into_iter()
            .map(|(path, member)| match self.members.get(path.as_str()) {
                Some(handle) => Ok((handle.data_offset, member)),
                None => Err(ArchiveError::NotFound(path)),
            })
            .collect();
        drop(runtime.spawn_blocking(move || match by_offset {
            Ok(wanted) => stream_subtree(source, codec, wanted, &tx),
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
        let member = self
            .members
            .get(inner)
            .ok_or_else(|| ArchiveError::NotFound(inner.to_string()))?;

        match self.codec {
            TarCodec::Plain => {
                let offset = member.data_offset;
                Ok(ArchiveEntryReader::spawn_with(runtime, Some(total), move |tx| {
                    let range = SourceRangeReader::new(source, offset, total);
                    pump_read(range, &tx, Some(total), ArchiveError::from);
                }))
            }
            codec => {
                let (target, offset) = (inner.to_string(), member.data_offset);
                Ok(ArchiveEntryReader::spawn_with(runtime, Some(total), move |tx| {
                    stream_compressed_member(source, codec, &target, offset, total, &tx);
                }))
            }
        }
    }
}

/// Parses a tar (decompressing the outer codec on the fly) into the
/// format-neutral entry list. ONE forward scan: read each header, record the
/// member, skip its data. Bounded memory — data is never buffered, only headers
/// and metadata records, each through a limit ([`MAX_MEMBER_METADATA_BYTES`]).
pub(super) fn parse(
    source: Arc<dyn ArchiveByteSource>,
    codec: TarCodec,
) -> Result<Vec<(RawEntry, TarMember)>, ArchiveError> {
    let (mut archive, input) = open_archive(source, codec)?;
    let mut out: Vec<(RawEntry, TarMember)> = Vec::new();
    let mut paths = PathBudget::new(MAX_PATH_BYTES);
    let mut xattr_budget = XattrBudget::for_archive();
    let mut undecoded: Vec<UndecodedName> = Vec::new();

    let mut entries = archive.entries().map_err(|err| input.faults.classify(err))?;
    while let Some(entry) = input.next_member(&mut entries) {
        let mut entry = entry?;
        let entry_type = entry.header().entry_type();

        // pax/GNU extension headers are metadata the `tar` crate folds into the
        // real entry; if one leaks through as its own entry type, skip it (it has
        // no browsable content). ❗ Before `pax_xattrs`, which would read such an
        // entry whole, whatever size it claims.
        if entry_type.is_pax_global_extensions()
            || entry_type.is_pax_local_extensions()
            || entry_type.is_gnu_longname()
            || entry_type.is_gnu_longlink()
        {
            continue;
        }

        let xattrs = pax_xattrs(&mut entry, &mut xattr_budget);
        let header = entry.header();

        // The stand-in for a name that isn't UTF-8 keeps every ASCII byte in
        // place, which is all the trailing `/` and `._` checks below look at;
        // `decode_names` replaces it once the scan has seen every name.
        let path = entry.path_bytes();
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
        // A directory is signalled by the type flag or a trailing slash. A
        // symlink is never a dir. Everything else (regular, hardlink, device,
        // fifo) is a browsable file — special files carry no data (size 0).
        let is_dir = !is_symlink && (entry_type.is_dir() || name.ends_with('/'));
        let size = if is_dir { 0 } else { header.size()? };
        let modified = header.mtime().ok().and_then(|m| i64::try_from(m).ok());
        // Every tar header carries a mode field; a header too damaged to parse
        // one answers `None` rather than a plausible default. Only the low nine
        // bits travel — setuid/setgid/sticky out of an untrusted archive are
        // never worth carrying.
        let mode = header.mode().ok().map(|m| m & 0o777).filter(|m| *m != 0);
        let data_offset = entry.raw_file_position();
        // A forward scan can't come back for a `._name`'s bytes, so a possible
        // sidecar is read as it passes; the index decides whether it pairs.
        let sidecar_xattrs = (!is_dir && !is_symlink && apple_double::sibling_sidecar_target(&name).is_some())
            .then(|| sidecar_xattrs(&mut entry, size, &mut xattr_budget))
            .flatten();

        out.push((
            RawEntry {
                name,
                is_dir,
                is_symlink,
                size: Some(size),
                // Tar stores no compressed per-entry size; report the plain size.
                compressed_size: size,
                modified,
                // Tar has no per-entry encryption.
                encrypted: false,
                mode,
                xattrs,
                sidecar_xattrs,
            },
            TarMember { data_offset },
        ));

        // Bound the index the same way the tree builder bounds nodes: a tar with
        // a hostile number of members can't balloon memory before `build_tree`
        // catches it.
        if out.len() > MAX_TREE_NODES {
            return Err(ArchiveError::TooLarge(format!(
                "tar exceeds the {MAX_TREE_NODES}-entry limit"
            )));
        }
    }

    xattr_budget.log_dropped();
    decode_names(&mut out, &undecoded);
    Ok(out)
}

/// A member name that isn't UTF-8, waiting for the scan to end.
struct UndecodedName {
    /// The index of its entry in the parse's output.
    entry: usize,
    bytes: Vec<u8>,
}

/// Decodes the names that aren't UTF-8 in one encoding they share. Only they
/// vote and only they change: a name that is UTF-8 stays as it is, whatever
/// else the archive holds. Shift_JIS needs one name only it explains, since most
/// accented names decode as it too; another encoding has to be recognized; and
/// Windows-1252 is the answer when unsure. `DETAILS.md` § "Filename encoding".
fn decode_names(entries: &mut [(RawEntry, TarMember)], undecoded: &[UndecodedName]) {
    let names = undecoded.iter().map(|name| &name.bytes);
    let encoding = ByteEncoding::plainly_shared_by(names.clone())
        .or_else(|| name_detect::detect(names).map(ByteEncoding::Detected))
        .unwrap_or(ByteEncoding::Windows1252);
    for name in undecoded {
        entries[name.entry].0.name = encoding.decode(&name.bytes);
    }
}

/// The prefix bsdtar writes each raw xattr under in a pax record (it also writes
/// `LIBARCHIVE.xattr.*`, the same value base64-encoded, which this skips).
const PAX_XATTR_PREFIX: &str = "SCHILY.xattr.";

/// The xattrs `entry`'s pax records carry, filtered to names a file may take,
/// each value capped like a sidecar and all of them by `budget`. A record that
/// won't parse adds nothing.
fn pax_xattrs<R: Read>(entry: &mut tar::Entry<'_, R>, budget: &mut XattrBudget) -> Vec<Xattr> {
    let Ok(Some(records)) = entry.pax_extensions() else {
        return Vec::new();
    };
    records
        .filter_map(Result::ok)
        .filter_map(|record| {
            let name = record.key().ok()?.strip_prefix(PAX_XATTR_PREFIX)?;
            let value = record.value_bytes();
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

/// Prefix-decodes a compressed tar to the member `target` whose data starts at
/// `offset` in the decoded stream, and streams its bytes. O(prefix): everything
/// before the member is decompressed and discarded.
fn stream_compressed_member(
    source: Arc<dyn ArchiveByteSource>,
    codec: TarCodec,
    target: &str,
    offset: u64,
    total: u64,
    tx: &ChunkTx,
) {
    let walked = for_each_member(source, codec, |entry| {
        if entry.raw_file_position() != offset {
            return skip_unless_closed(entry, || tx.is_closed(), |err| tx.send_err(err));
        }
        pump_read(entry, tx, Some(total), ArchiveError::from);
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
    while let Some(entry) = input.next_member(&mut entries) {
        if visit(&mut entry?).is_break() {
            return Ok(ControlFlow::Break(()));
        }
    }
    Ok(ControlFlow::Continue(()))
}

/// The most a tar may put between one member's data and the next's: the headers,
/// long-name, long-link, and pax records of one member, which the `tar` crate
/// reads whole before it hands the member over. Past it the read stops there and
/// the archive is `TooLarge`.
///
/// 48 MiB fits the largest xattr we carry (`apple_double::MAX_SIDECAR_BYTES`, 16
/// MiB) as bsdtar writes it, raw and again in base64 (38 MiB). Names need a
/// thousandth of that.
const MAX_MEMBER_METADATA_BYTES: u64 = 48 * 1024 * 1024;

/// What the `tar` parser may still read of its input. Each member handed over
/// grants its data plus [`MAX_MEMBER_METADATA_BYTES`] for whatever describes the
/// next one, so metadata is what the limit catches, however long the data is.
#[derive(Clone)]
struct Allowance(Arc<AtomicU64>);

impl Allowance {
    fn grant(&self, data: u64) {
        self.0
            .store(data.saturating_add(MAX_MEMBER_METADATA_BYTES), Ordering::Relaxed);
    }
}

/// The `tar` parser's input: the decoded stream, tapped, read within its
/// [`Allowance`].
struct TarInput {
    decoded: Tapped<Box<dyn Read + Send>>,
    allowance: Allowance,
}

impl Read for TarInput {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.allowance.0.load(Ordering::Relaxed);
        if left == 0 && !buf.is_empty() {
            // `OutOfMemory` is what `ArchiveError` types as `TooLarge`.
            return Err(io::Error::new(
                io::ErrorKind::OutOfMemory,
                format!("a tar member's metadata exceeds the {MAX_MEMBER_METADATA_BYTES}-byte limit"),
            ));
        }
        let within = buf.len().min(usize::try_from(left).unwrap_or(usize::MAX));
        let read = self.decoded.read(&mut buf[..within])?;
        self.allowance.0.store(left - read as u64, Ordering::Relaxed);
        Ok(read)
    }
}

/// The parser's side of its input: the faults it met, and its allowance.
struct InputState {
    faults: InputFaults,
    allowance: Allowance,
}

impl InputState {
    /// The next member, its error classified and its data granted. ❗ Every walk
    /// goes through here: a member taken straight off `entries` grants nothing,
    /// so the walk would stop inside its data.
    fn next_member<'a>(
        &self,
        entries: &mut tar::Entries<'a, TarInput>,
    ) -> Option<Result<tar::Entry<'a, TarInput>, ArchiveError>> {
        let mut entry = match entries.next()? {
            Ok(entry) => entry,
            Err(err) => return Some(Err(self.faults.classify(err).into())),
        };
        self.allowance.grant(stored_len(&mut entry));
        Some(Ok(entry))
    }
}

/// The bytes `entry`'s data takes in the stream, padding included. A GNU sparse
/// member's `size` is its unpacked one, holes and all, so its stored size comes
/// from where the `tar` crate takes it: the pax `size` record, else the header.
fn stored_len(entry: &mut tar::Entry<'_, TarInput>) -> u64 {
    let size = if entry.header().entry_type().is_gnu_sparse() {
        pax_size(entry).unwrap_or_else(|| entry.header().entry_size().unwrap_or(0))
    } else {
        entry.size()
    };
    size.checked_next_multiple_of(512).unwrap_or(u64::MAX)
}

/// The first pax `size` record's value, when it has a valid one.
fn pax_size(entry: &mut tar::Entry<'_, TarInput>) -> Option<u64> {
    let records = entry.pax_extensions().ok()??;
    let record = records
        .map_while(Result::ok)
        .find(|record| record.key() == Ok("size"))?;
    record.value().ok()?.parse().ok()
}

/// The `tar` parser over `source`'s decoded stream, and its input's state: a
/// header or skip failure (`tar` says "unexpected EOF during skip" as `Other`)
/// on bytes that arrived fine is damage, so the parser's errors pass
/// [`InputFaults::classify`] (`super::damage`), and [`InputState::next_member`]
/// keeps each member's metadata within the [`Allowance`]. Entry reads need no
/// classifying: they only pass the input's own errors up.
fn open_archive(
    source: Arc<dyn ArchiveByteSource>,
    codec: TarCodec,
) -> Result<(tar::Archive<TarInput>, InputState), ArchiveError> {
    let decoded = open_tar_decoder(codec, Box::new(SourceReader::new(source)))?;
    let faults = InputFaults::default();
    let allowance = Allowance(Arc::new(AtomicU64::new(MAX_MEMBER_METADATA_BYTES)));
    let input = TarInput {
        decoded: faults.tap(decoded),
        allowance: allowance.clone(),
    };
    Ok((tar::Archive::new(input), InputState { faults, allowance }))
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

/// One-pass subtree extract: decode the tar stream ONCE and stream every file in
/// `wanted` (keyed by the decoded-stream data offset of the member the tree kept
/// for its path) in archive order. Members not in `wanted` are read through the
/// one decoder and dropped (the honest single-pass cost). Stops as soon as every
/// wanted file has been delivered, so a subtree near the front doesn't decode
/// the whole tail.
fn stream_subtree(
    source: Arc<dyn ArchiveByteSource>,
    codec: TarCodec,
    mut wanted: HashMap<u64, SubtreeMember>,
    tx: &SubtreeTx,
) {
    if wanted.is_empty() {
        return;
    }
    let walked = for_each_member(source, codec, |entry| {
        // By offset, so a name stored twice serves the member the tree kept,
        // once. A quarantined entry is never wanted (it isn't in the tree).
        let Some(member) = wanted.remove(&entry.raw_file_position()) else {
            // Not in the subtree: skip, still one forward pass, pulsing per
            // dropped chunk.
            return skip_unless_closed(entry, || !tx.pulse(), |err| tx.send_err(err));
        };
        let size = member.size;
        if !tx.send_member(member) {
            return ControlFlow::Break(()); // consumer gone: stop decoding
        }
        if let Err(err) = pump_chunks(
            &mut *entry,
            Some(size),
            |chunk| tx.send_chunk(chunk),
            ArchiveError::from,
        ) {
            tx.send_err(err);
            return ControlFlow::Break(());
        }
        match tx.delivery() {
            Delivery::Gone => return ControlFlow::Break(()),
            // Nothing past it is wanted: stop here, rather than decode its rest.
            Delivery::Released if wanted.is_empty() => return ControlFlow::Break(()),
            // A compressed stream can't seek: decode its rest and drop it.
            Delivery::Released => return skip_unless_closed(entry, || !tx.pulse(), |err| tx.send_err(err)),
            // A tar member carries no checksum of its own; the codec's frame
            // checks ran as its bytes decoded.
            Delivery::Whole if !tx.send_end() => return ControlFlow::Break(()),
            Delivery::Whole => {}
        }
        if wanted.is_empty() {
            return ControlFlow::Break(()); // whole subtree delivered: don't decode the tail
        }
        ControlFlow::Continue(())
    });
    if let Err(err) = walked {
        tx.send_err(err);
    }
}

#[cfg(test)]
#[path = "tar_codecs_test.rs"]
mod tar_codecs_test;
