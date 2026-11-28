//! A single compressed file (`notes.txt.gz`, `.bz2`, `.xz`, `.zst`, `.lz4`,
//! `.br`, `.Z`) as a one-file archive: a folder holding the one decompressed
//! file, the way 7-Zip and Total Commander show it.
//!
//! The "index" is what the stream's own header and trailer say, read without
//! decoding anything: the inner name (gzip's FNAME field, else the outer name
//! minus its suffix), a date (gzip's MTIME, else the outer file's), and a size
//! only where the format records one (DETAILS § "Single compressed files"). The
//! one entry still passes the shared sanitizer and tree builder, so the Zip Slip
//! guarantee holds here as everywhere.
//!
//! Reading it is one sequential decode from the start, through the shared
//! [`open_decoder`], read to the stream's end: a single compressed file has
//! nothing to seek past, so `open_read` and the one-pass subtree extract do the
//! same thing.

use std::collections::HashMap;
use std::io::Read;
use std::sync::Arc;

use cmdr_fs::rt::Runtime;

use super::error::ArchiveError;
use super::extract::{SubtreeMember, SubtreeTx};
use super::format::{Compression, decompressed_name, open_decoder};
use super::name::{SanitizedName, sanitize_entry_name};
use super::raw::RawEntry;
use super::reader::{ArchiveEntryReader, CHUNK_SIZE, ChunkTx, pump_chunks, pump_read};
use super::source::{ArchiveByteSource, SourceReader};

/// What the reading core can't learn from a compressed stream's bytes but a
/// single compressed file needs: the archive file's own name (its one entry is
/// named after it when the stream records no name) and its date (the entry's,
/// when the stream records none, as `gunzip` and `xz -d` give their output the
/// compressed file's date). Every other format ignores it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct OuterFile<'a> {
    /// The archive file's name (`notes.txt.gz`), no directory part.
    pub(super) name: &'a str,
    /// The archive file's last-modified time, Unix seconds.
    pub(super) modified: Option<i64>,
}

/// The one-file store: the codec, the one entry's sanitized path, and whether
/// the size the tree holds is exact (declared to the copy engine as the stream's
/// length) or only what a header claims (shown, never promised).
pub(super) struct CompressedStore {
    compression: Compression,
    /// The one entry's path. `None` only if the tree dropped it, which a single
    /// accepted name never is.
    member: Option<String>,
    size_is_exact: bool,
}

/// What the parse learned, beyond the entry list: whether the entry's size is
/// exact.
pub(super) struct Parsed {
    pub(super) entries: Vec<(RawEntry, ())>,
    pub(super) size_is_exact: bool,
}

impl CompressedStore {
    pub(super) fn new(compression: Compression, members: HashMap<String, ()>, size_is_exact: bool) -> Self {
        Self {
            compression,
            member: members.into_keys().next(),
            size_is_exact,
        }
    }

    /// The length the copy engine may hold a read of the entry to: its size when
    /// that's exact, else `None` (read to the stream's end).
    pub(super) fn declared_length(&self, size: Option<u64>) -> Option<u64> {
        if self.size_is_exact { size } else { None }
    }

    /// Opens a streaming reader over the decompressed file at `inner`: one decode
    /// from the start of the stream to its end.
    pub(super) fn open_read(
        &self,
        inner: &str,
        length: Option<u64>,
        source: Arc<dyn ArchiveByteSource>,
        runtime: &Runtime,
    ) -> Result<ArchiveEntryReader, ArchiveError> {
        if self.member.as_deref() != Some(inner) {
            return Err(ArchiveError::NotFound(inner.to_string()));
        }
        let compression = self.compression;
        Ok(ArchiveEntryReader::spawn_with(runtime, length, move |tx| {
            stream_entry(source, compression, &tx);
        }))
    }

    /// What the one-pass producer ([`stream_subtree`]) owns on its blocking
    /// thread.
    pub(super) fn subtree_job(&self) -> SubtreeJob {
        SubtreeJob {
            compression: self.compression,
            member: self.member.clone(),
            size_is_exact: self.size_is_exact,
        }
    }
}

/// The one-pass producer's share of the store.
pub(super) struct SubtreeJob {
    compression: Compression,
    member: Option<String>,
    size_is_exact: bool,
}

/// The one-pass subtree extract: the one member, if it's wanted, decoded to the
/// stream's end. A copy holds every member to its size, so a member whose size
/// isn't exact is measured by a counting pass first (the same price
/// [`ArchiveIndex::open_read_for_copy`](super::ArchiveIndex::open_read_for_copy)
/// pays), and that pass stops as soon as the consumer leaves.
pub(super) fn stream_subtree(
    source: Arc<dyn ArchiveByteSource>,
    job: SubtreeJob,
    mut wanted: HashMap<String, SubtreeMember>,
    tx: &SubtreeTx,
) {
    let SubtreeJob {
        compression,
        member,
        size_is_exact,
    } = job;
    let Some(mut member) = member.and_then(|path| wanted.remove(&path)) else {
        return;
    };
    if !size_is_exact {
        match count_decoded(&source, compression, || tx.is_closed()) {
            Ok(Some(size)) => member.size = size,
            Ok(None) => return,
            Err(err) => return tx.send_err(err),
        }
    }
    if !tx.send_member(member) {
        return;
    }
    let decoded = open_decoder(compression, Box::new(SourceReader::new(source)))
        .and_then(|decoder| pump_chunks(decoder, None, |chunk| tx.send_chunk(chunk), ArchiveError::from));
    if let Err(err) = decoded {
        tx.send_err(err);
    }
}

/// Decodes the whole stream keeping nothing, and answers how many bytes it held;
/// `None` once `gone` says nobody wants the answer anymore (checked per chunk).
fn count_decoded(
    source: &Arc<dyn ArchiveByteSource>,
    compression: Compression,
    gone: impl Fn() -> bool,
) -> Result<Option<u64>, ArchiveError> {
    let mut decoder = open_decoder(compression, Box::new(SourceReader::new(Arc::clone(source))))?;
    let mut scratch = vec![0u8; CHUNK_SIZE];
    let mut total = 0u64;
    loop {
        if gone() {
            return Ok(None);
        }
        match decoder.read(&mut scratch)? {
            0 => return Ok(Some(total)),
            n => total += n as u64,
        }
    }
}

/// Decodes the whole stream into `tx`, to its end.
fn stream_entry(source: Arc<dyn ArchiveByteSource>, compression: Compression, tx: &ChunkTx) {
    match open_decoder(compression, Box::new(SourceReader::new(source))) {
        Ok(decoder) => pump_read(decoder, tx, None, ArchiveError::from),
        Err(err) => tx.send_err(err),
    }
}

/// Reads what the stream records about its one file (no decoding) and names it.
pub(super) fn parse(
    source: Arc<dyn ArchiveByteSource>,
    compression: Compression,
    outer: OuterFile<'_>,
) -> Result<Parsed, ArchiveError> {
    let header = read_header(&source, compression)?;
    let name = entry_name(header.name.as_deref(), outer)?;
    let modified = header.modified.or(outer.modified);
    let entry = RawEntry {
        name,
        is_dir: false,
        is_symlink: false,
        size: header.size,
        compressed_size: source.size(),
        modified,
        encrypted: false,
        // No compression format records a mode; `gunzip` copies the `.gz`'s,
        // which this layer can't see. The copy engine lands it as a new file.
        mode: None,
        xattrs: Vec::new(),
        sidecar_bytes: None,
    };
    Ok(Parsed {
        entries: vec![(entry, ())],
        size_is_exact: header.size_is_exact,
    })
}

/// What a stream's header (or trailer) records about the file it holds.
#[derive(Debug, Default, PartialEq, Eq)]
struct StreamFacts {
    /// The original file name (gzip's FNAME), raw.
    name: Option<Vec<u8>>,
    /// The original file's date (gzip's MTIME), Unix seconds.
    modified: Option<i64>,
    /// The decompressed size, when the format records one.
    size: Option<u64>,
    /// Whether `size` is exact for the WHOLE file (an xz index covers every
    /// stream) or only for the first frame (a zstd or LZ4 header).
    size_is_exact: bool,
}

/// The bytes a zstd or LZ4 frame header can take, magic included: enough for
/// either to reach its content-size field.
const FRAME_HEADER_PROBE: usize = 18;

fn read_header(source: &Arc<dyn ArchiveByteSource>, compression: Compression) -> Result<StreamFacts, ArchiveError> {
    match compression {
        Compression::Gzip => gzip_facts(source),
        Compression::Xz => Ok(xz_facts(source)),
        Compression::Zstd => Ok(StreamFacts {
            size: zstd_frame_content_size(&read_prefix(source, FRAME_HEADER_PROBE)?),
            ..StreamFacts::default()
        }),
        Compression::Lz4 => Ok(StreamFacts {
            size: lz4_frame_content_size(&read_prefix(source, FRAME_HEADER_PROBE)?),
            ..StreamFacts::default()
        }),
        // These record no name, date, or size.
        Compression::Bzip2 | Compression::Brotli | Compression::Lzw => Ok(StreamFacts::default()),
    }
}

/// The first `len` bytes of `source` (fewer when it's shorter).
fn read_prefix(source: &Arc<dyn ArchiveByteSource>, len: usize) -> Result<Vec<u8>, ArchiveError> {
    let mut buf = Vec::with_capacity(len);
    SourceReader::new(Arc::clone(source))
        .take(len as u64)
        .read_to_end(&mut buf)?;
    Ok(buf)
}

/// gzip's header: FNAME and MTIME (0 means "none recorded"). Its ISIZE trailer
/// is deliberately NOT read as a size: it's the LAST member's size mod 2^32, so a
/// file past 4 GiB or a multi-member file would list a wrong number.
fn gzip_facts(source: &Arc<dyn ArchiveByteSource>) -> Result<StreamFacts, ArchiveError> {
    // `GzDecoder::new` parses the header before any deflate data is read; the
    // FNAME it holds is capped by `flate2` (64 KiB).
    let decoder = flate2::read::GzDecoder::new(SourceReader::new(Arc::clone(source)));
    let header = decoder
        .header()
        .ok_or_else(|| ArchiveError::Corrupt("gzip: no valid header".to_string()))?;
    Ok(StreamFacts {
        name: header.filename().map(<[u8]>::to_vec),
        modified: Some(i64::from(header.mtime())).filter(|secs| *secs != 0),
        size: None,
        size_is_exact: false,
    })
}

/// xz's indexes: every stream's index lists every block's uncompressed size, so
/// their sum is exact for the whole file, read from the tail with no decoding
/// (`xz --list` does the same). A file whose indexes don't add up lists no size;
/// the decode then reports what's wrong.
fn xz_facts(source: &Arc<dyn ArchiveByteSource>) -> StreamFacts {
    match lzma_rust2::xz_uncompressed_size(SourceReader::new(Arc::clone(source))) {
        Ok(size) => StreamFacts {
            size: Some(size),
            size_is_exact: true,
            ..StreamFacts::default()
        },
        Err(e) => {
            log::debug!(target: "archive", "The xz index didn't give a size: {e}");
            StreamFacts::default()
        }
    }
}

/// The content size a zstd frame header records, if it records one. Only the
/// FIRST frame's: a concatenation (`cat a.zst b.zst`) decodes to more, which is
/// why the store never declares it as the stream's length.
fn zstd_frame_content_size(header: &[u8]) -> Option<u64> {
    let rest = header.strip_prefix(&[0x28, 0xb5, 0x2f, 0xfd])?;
    let descriptor = *rest.first()?;
    let single_segment = descriptor & 0x20 != 0;
    let fcs_flag = descriptor >> 6;
    let dict_id_len = match descriptor & 0x03 {
        0 => 0,
        1 => 1,
        2 => 2,
        _ => 4,
    };
    let fcs_len = match (fcs_flag, single_segment) {
        (0, false) => return None,
        (0, true) => 1,
        (1, _) => 2,
        (2, _) => 4,
        _ => 8,
    };
    let start = 1 + usize::from(!single_segment) + dict_id_len;
    let field = rest.get(start..start + fcs_len)?;
    let mut bytes = [0u8; 8];
    bytes[..fcs_len].copy_from_slice(field);
    let value = u64::from_le_bytes(bytes);
    // The two-byte form is offset by 256 (the zstd format spec, § "Frame_Content_Size").
    Some(if fcs_len == 2 { value + 256 } else { value })
}

/// The content size an LZ4 frame descriptor records (`lz4 --content-size`), if
/// it records one. The first frame's only, as for zstd.
fn lz4_frame_content_size(header: &[u8]) -> Option<u64> {
    let rest = header.strip_prefix(&[0x04, 0x22, 0x4d, 0x18])?;
    let flags = *rest.first()?;
    // Version 01 is the only one the format defines; bit 3 is "content size".
    if flags >> 6 != 0b01 || flags & 0x08 == 0 {
        return None;
    }
    let field: [u8; 8] = rest.get(2..10)?.try_into().ok()?;
    Some(u64::from_le_bytes(field))
}

/// The one entry's name: gzip's FNAME when it's a clean single name, else the
/// outer name minus its suffix (`notes.txt.gz` → `notes.txt`), else the outer
/// name itself. Every candidate goes through the sanitizer, and a recorded name
/// with a separator in it is refused outright (gzip strips directories when it
/// writes FNAME, so one that has any is hostile or broken).
fn entry_name(recorded: Option<&[u8]>, outer: OuterFile<'_>) -> Result<String, ArchiveError> {
    let recorded = recorded.and_then(|bytes| std::str::from_utf8(bytes).ok());
    [recorded, decompressed_name(outer.name), Some(outer.name)]
        .into_iter()
        .flatten()
        .find_map(single_clean_name)
        .ok_or_else(|| ArchiveError::Corrupt("the compressed file has no usable name".to_string()))
}

/// `name` when it's one safe path component, as the sanitizer accepts it.
fn single_clean_name(name: &str) -> Option<String> {
    if name.contains(['/', '\\']) {
        return None;
    }
    match sanitize_entry_name(name) {
        SanitizedName::Accepted(path) => Some(path),
        SanitizedName::Quarantined(_) => None,
    }
}

#[cfg(test)]
#[path = "compressed_test.rs"]
mod tests;
