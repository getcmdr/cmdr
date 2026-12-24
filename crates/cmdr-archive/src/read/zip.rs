//! The zip format: central-directory parse and per-entry streaming decompress,
//! driving rc-zip's sans-IO state machines over an [`ArchiveByteSource`].
//!
//! This is the zip half of the multi-format core. It produces the same
//! format-neutral [`RawEntry`] list every format feeds into the shared tree
//! builder ([`super::index`]), and opens an [`ArchiveEntryReader`] the same way.
//! Everything zip-specific (rc-zip's `ArchiveFsm` / `EntryFsm`, the encryption GP
//! flag) lives here; the index and volume layers stay format-agnostic.

use std::io::Read;
use std::sync::Arc;

use jiff::tz::TimeZone;
use rc_zip::fsm::{ArchiveFsm, EntryFsm, FsmResult};
use rc_zip::parse::Method;
use rc_zip::{Entry, EntryKind};
use zip::ZipArchive;
use zip::result::ZipError;

use cmdr_fs::rt::Runtime;

use super::error::ArchiveError;
use super::link_target::LinkTarget;
use super::raw::RawEntry;
use super::reader::{ArchiveEntryReader, CHUNK_SIZE, ChunkTx};
use super::source::{ArchiveByteSource, SourceReader};
use super::zip_times;

/// General-purpose bit flag 0: the entry is encrypted (traditional PKWARE
/// ZipCrypto or WinZip AES). rc-zip parses the entry but does NOT decrypt, so an
/// encrypted entry's bytes are read through the `zip` crate's `by_index_decrypt`
/// (see [`open_read`]).
const GP_FLAG_ENCRYPTED: u16 = 1 << 0;

/// A zip entry's read handle: the rc-zip [`Entry`], which drives the plaintext
/// decode and carries the local header offset the decrypt path pairs it by (see
/// [`run_decrypt_producer`]).
pub(super) struct ZipHandle {
    entry: Entry,
    /// The entry's place in the central directory, which tells it from every
    /// other one, where a name or a header offset can be shared.
    ordinal: usize,
}

impl ZipHandle {
    /// Where the entry's local header starts in the archive.
    pub(super) fn header_offset(&self) -> u64 {
        self.entry.header_offset
    }

    /// The entry's place in the central directory.
    pub(super) fn ordinal(&self) -> usize {
        self.ordinal
    }
}

/// Whether the entry is a directory: signalled either by the mode bits or
/// (very commonly) by its name. A symlink is never one.
fn is_dir_entry(entry: &Entry) -> bool {
    entry.kind() != EntryKind::Symlink
        && (entry.kind() == EntryKind::Directory || names_a_folder(&entry.name, entry.uncompressed_size))
}

/// Whether an entry's name alone says it's a folder: a `/` at its end, or, for an entry holding
/// nothing, a `\`. Windows tools that store paths with `\` end a folder's that way, some without the
/// folder attribute (.NET Framework before 4.6.1). Read as a file, it would hide all it holds.
pub(crate) fn names_a_folder(shown_name: &str, size: u64) -> bool {
    shown_name.ends_with('/') || (size == 0 && shown_name.ends_with('\\'))
}

/// Whether the entry is encrypted: general-purpose flag bit 0, or the AE-x
/// (WinZip AES) marker method.
fn is_encrypted(entry: &Entry) -> bool {
    entry.flags & GP_FLAG_ENCRYPTED != 0 || entry.method == Method::Aex
}

/// The POSIX permission bits this entry recorded, or `None` when it recorded
/// none.
///
/// rc-zip has already decided whether the external attributes hold a unix mode:
/// it reads them as one only for a Unix or macOS creator, and turns a
/// Windows/DOS creator's attributes into the `0o666`/`0o777` stand-in that the
/// DOS read-only flag is the whole of. That stand-in is not a mode anybody
/// recorded, but it is indistinguishable from one here — which is fine, because
/// the copy engine folds whatever it gets through the destination's own
/// creation mode (`transfer/volume/landed_mode.rs`), where `0o666` lands
/// exactly where a plain new file would.
///
/// Only the low nine bits travel. setuid, setgid, and sticky are dropped on
/// purpose: an archive is untrusted input, and no zip is a good enough reason to
/// hand a landed file one of those.
fn recorded_permission_bits(entry: &Entry) -> Option<u32> {
    let bits = entry.mode.0 & 0o777;
    (bits != 0).then_some(bits)
}

/// Parses the central directory into the format-neutral entry list the tree
/// builder consumes, each paired with its [`ZipHandle`] (the read handle a later
/// [`open_read`] uses). This is the only I/O in the zip parse path.
pub(super) fn parse(source: &dyn ArchiveByteSource) -> Result<Vec<(RawEntry, ZipHandle)>, ArchiveError> {
    parse_in(source, &TimeZone::system())
}

/// [`parse`] with the zone that stands for "local" spelled out, so a test
/// doesn't depend on the machine's.
fn parse_in(source: &dyn ArchiveByteSource, local_zone: &TimeZone) -> Result<Vec<(RawEntry, ZipHandle)>, ArchiveError> {
    let entries = parse_central_directory(source)?;
    // rc-zip reads a DOS-only entry's time as UTC; it's the writer's wall clock.
    let dos_only = zip_times::dos_only_wall_clocks(source, &entries);
    if dos_only.is_none() {
        log::debug!(
            target: "archive",
            "Couldn't cross-check the zip's entry times; DOS-only times stay read as UTC"
        );
    }
    Ok(entries
        .into_iter()
        .enumerate()
        .map(|(ordinal, entry)| {
            let modified = dos_only
                .as_ref()
                .and_then(|walls| walls[ordinal])
                .and_then(|wall| zip_times::wall_clock_to_unix(wall, local_zone))
                .unwrap_or_else(|| entry.modified.timestamp());
            let encrypted = is_encrypted(&entry);
            let raw = RawEntry {
                name: entry.name.clone(),
                is_dir: is_dir_entry(&entry),
                link: (entry.kind() == EntryKind::Symlink).then_some(LinkTarget::InData),
                size: Some(entry.uncompressed_size),
                compressed_size: entry.compressed_size,
                modified: Some(modified),
                encrypted,
                mode: recorded_permission_bits(&entry),
                // A zip's xattrs live in `__MACOSX` sidecars, read on demand.
                xattrs: Vec::new(),
                sidecar_xattrs: None,
            };
            (raw, ZipHandle { entry, ordinal })
        })
        .collect())
}

/// One central-directory entry as an edit has to know it.
pub(crate) struct ZipListing {
    /// Where its local header starts: what pairs it with the writer's entry for
    /// it (the `zip` crate's `ZipFile::header_start`). ❌ Not the ordinal, which
    /// that crate shifts when it collapses a duplicate name.
    pub(crate) header_offset: u64,
    /// Its name as the reader decodes it, separators as stored. The `zip` crate
    /// decodes a name lacking the UTF-8 flag as CP437, where rc-zip detects
    /// Shift-JIS too, so the two can disagree on what an entry is called.
    pub(crate) name: String,
    /// Whether the reader takes it for a folder.
    pub(crate) is_dir: bool,
    /// Where the tree shows it, or `None` when it shows it nowhere: a sidecar, a
    /// name that climbs out or nests too deep, a file under a file or at a
    /// folder's path, the earlier of two files at one path. So the paths are also
    /// what extracting a folder writes out.
    pub(crate) shown_at: Option<Arc<str>>,
}

/// Every central-directory entry, in directory order, without the tree
/// (`shown_at` is `None` throughout): enough for an edit that only adds.
pub(crate) fn zip_names(source: &dyn ArchiveByteSource) -> Result<Vec<ZipListing>, ArchiveError> {
    Ok(parse_central_directory(source)?
        .into_iter()
        .map(|entry| ZipListing {
            header_offset: entry.header_offset,
            is_dir: is_dir_entry(&entry),
            name: entry.name,
            shown_at: None,
        })
        .collect())
}

/// The tree, and every central-directory entry in directory order with where
/// the tree shows it, from one parse.
pub(crate) fn zip_listing(
    source: &dyn ArchiveByteSource,
) -> Result<(super::ArchiveIndex, Vec<ZipListing>), ArchiveError> {
    let parsed = parse(source)?;
    let mut entries: Vec<ZipListing> = parsed
        .iter()
        .map(|(raw, handle)| ZipListing {
            header_offset: handle.header_offset(),
            name: raw.name.clone(),
            is_dir: raw.is_dir,
            shown_at: None,
        })
        .collect();
    let index = super::ArchiveIndex::from_zip(parsed)?;
    // A file by the tree's own handle for it, ❌ never by its name: two entries
    // can share a path, and the tree picks one.
    for (path, ordinal) in index.zip_files() {
        entries[ordinal].shown_at = Some(Arc::clone(path));
    }
    for entry in entries.iter_mut().filter(|entry| entry.is_dir) {
        if let super::SanitizedName::Accepted(path) = super::sanitize_entry_name(&entry.name)
            && index.is_directory(&path) == Some(true)
        {
            entry.shown_at = Some(Arc::from(path));
        }
    }
    Ok((index, entries))
}

/// Drives rc-zip's central-directory state machine over the byte source,
/// returning the flat entry list.
fn parse_central_directory(source: &dyn ArchiveByteSource) -> Result<Vec<Entry>, ArchiveError> {
    let size = source.size();
    if size == 0 {
        // rc-zip would report an EOCD-not-found; short-circuit for clarity.
        return Err(ArchiveError::NotAnArchive);
    }

    let mut fsm = ArchiveFsm::new(size);
    loop {
        if let Some(offset) = fsm.wants_read() {
            let space = fsm.space();
            let n = source.read_at(offset, space)?;
            if n == 0 {
                return Err(ArchiveError::Corrupt(
                    "unexpected end of file while reading the central directory".to_string(),
                ));
            }
            fsm.fill(n);
        }

        fsm = match fsm.process()? {
            FsmResult::Done(archive) => return Ok(archive.entries().cloned().collect()),
            FsmResult::Continue(next) => next,
        };
    }
}

/// Opens a streaming reader over the decompressed bytes of `handle`'s entry,
/// pulling compressed bytes from `source`.
///
/// A plaintext entry drives rc-zip's `EntryFsm` (`password` is ignored). An
/// encrypted entry — legacy PKWARE ZipCrypto (what macOS Archive Utility / `zip -e`
/// produce) OR WinZip AES (AE-1/AE-2, `7z -mem=AES256` / recent WinZip) — needs the
/// `zip` crate's decrypt path: with no `password`, returns [`ArchiveError::Encrypted`]
/// (the "needs a password" signal); with one, decrypts the entry at the same local
/// header offset (see [`run_decrypt_producer`]). Both encryption kinds share this path — the `zip`
/// crate picks the cipher from the entry's own metadata. A wrong password is caught
/// deterministically at open for AES (its 2-byte verifier) and probabilistically for
/// ZipCrypto (a 1/256 slip caught late at the end-of-stream CRC).
pub(super) fn open_read(
    handle: &ZipHandle,
    source: Arc<dyn ArchiveByteSource>,
    password: Option<&[u8]>,
    runtime: &Runtime,
) -> Result<ArchiveEntryReader, ArchiveError> {
    let total_size = handle.entry.uncompressed_size;
    if is_encrypted(&handle.entry) {
        let Some(password) = password else {
            return Err(ArchiveError::Encrypted);
        };
        let header_offset = handle.entry.header_offset;
        let password = password.to_vec();
        return Ok(ArchiveEntryReader::spawn_with(runtime, Some(total_size), move |tx| {
            run_decrypt_producer(source, header_offset, &password, &tx);
        }));
    }
    let entry = handle.entry.clone();
    Ok(ArchiveEntryReader::spawn_with(runtime, Some(total_size), move |tx| {
        run_producer(source, entry, tx)
    }))
}

/// The blocking producer: drives rc-zip's entry state machine to completion,
/// sending each decompressed chunk over `tx`. Runs on a `spawn_blocking` thread.
fn run_producer(source: Arc<dyn ArchiveByteSource>, entry: Entry, tx: ChunkTx) {
    // The entry data begins at its local header; the fsm parses that header then
    // the compressed data as one forward stream.
    let mut offset = entry.header_offset;
    let mut fsm = EntryFsm::new(Some(entry), None);
    let mut out = vec![0u8; CHUNK_SIZE];
    // The fsm reads ahead (its buffer always has spare room), so it asks to read
    // past the entry's own bytes into the central directory — and reaches the
    // real file end even for a complete entry. So EOF alone isn't truncation;
    // only EOF *plus* a `process` that then makes no progress is.
    let mut at_eof = false;

    loop {
        if fsm.wants_read() && !at_eof {
            let space = fsm.space();
            let n = match source.read_at(offset, space) {
                Ok(n) => n,
                Err(err) => {
                    tx.send_err(ArchiveError::from(err));
                    return;
                }
            };
            if n == 0 {
                at_eof = true;
            } else {
                offset += n as u64;
                fsm.fill(n);
            }
        }

        match fsm.process(&mut out) {
            Ok(FsmResult::Continue((next, outcome))) => {
                fsm = next;
                if outcome.bytes_written > 0 {
                    if !tx.send(out[..outcome.bytes_written].to_vec()) {
                        return; // consumer dropped the reader: cancel
                    }
                } else if at_eof && outcome.bytes_read == 0 {
                    // At EOF with no bytes consumed or produced: the fsm still
                    // wants input it can't get — the entry is truncated. Bail with
                    // a typed error instead of spinning.
                    tx.send_err(ArchiveError::Corrupt("archive entry data is truncated".to_string()));
                    return;
                }
            }
            Ok(FsmResult::Done(_)) => return,
            Err(err) => {
                tx.send_err(ArchiveError::from(err));
                return;
            }
        }
    }
}

/// The decrypt producer for an encrypted entry (ZipCrypto or WinZip AES): opens
/// the entry whose local header starts at `header_offset` through the `zip` crate
/// over a fresh [`SourceReader`] and streams the decrypted, decompressed bytes.
/// Runs on a `spawn_blocking` thread.
///
/// The `zip` crate re-parses the central directory itself and picks the cipher
/// from the entry's metadata. A wrong AES password fails at `by_index_decrypt`
/// (its 2-byte verifier) and maps via [`map_zip_err`]. A wrong ZipCrypto password
/// may slip its 1-byte open check (~1/256) and surface late as an end-of-stream
/// CRC mismatch, handled in [`pump_decrypt`].
fn run_decrypt_producer(source: Arc<dyn ArchiveByteSource>, header_offset: u64, password: &[u8], tx: &ChunkTx) {
    let reader = SourceReader::new(source);
    let mut archive = match ZipArchive::new(reader) {
        Ok(archive) => archive,
        Err(err) => return tx.send_err(map_zip_err(err)),
    };
    let Some(index) = zip_crate_index_at(&archive, header_offset) else {
        return tx.send_err(ArchiveError::Unsupported(
            "an encrypted entry the decrypting library can't tell apart from a same-named one".to_string(),
        ));
    };
    let mut file = match archive.by_index_decrypt(index, password) {
        Ok(file) => file,
        Err(err) => return tx.send_err(map_zip_err(err)),
    };
    pump_decrypt(&mut file, tx);
}

/// The `zip` crate's index for the entry whose local header starts at
/// `header_offset`, or `None` when it has none.
///
/// Its central-directory ordinal won't do: the `zip` crate keys entries by raw
/// name and folds a duplicate into the earlier one's slot, so every index after
/// a duplicate is one short of rc-zip's. The header offset is what both crates
/// agree on. `None` means the `zip` crate dropped the entry in such a fold, and
/// decrypting a neighbor in its place would hand back the wrong bytes under a
/// passing CRC.
fn zip_crate_index_at<R: Read + std::io::Seek>(archive: &ZipArchive<R>, header_offset: u64) -> Option<usize> {
    (0..archive.len()).find(|&index| {
        archive
            .by_index_data(index)
            .is_ok_and(|entry| entry.header_start() == header_offset)
    })
}

/// Pumps a decrypted entry stream into the chunk sink in bounded blocks (peak
/// memory `CHANNEL_CAPACITY × CHUNK_SIZE`, never the whole entry).
///
/// An `InvalidData` I/O error at end of stream is an integrity check failing —
/// ZipCrypto's ~1/256 wrong password that slipped its 1-byte open check, or a
/// WinZip AES HMAC mismatch — so it maps to [`ArchiveError::WrongPassword`].
/// Classifies by the io ERROR KIND, not its message.
fn pump_decrypt(mut reader: impl Read, tx: &ChunkTx) {
    let mut buf = vec![0u8; CHUNK_SIZE];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => {
                if !tx.send(buf[..n].to_vec()) {
                    return; // consumer dropped the reader: cancel
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::InvalidData => {
                return tx.send_err(ArchiveError::WrongPassword);
            }
            Err(err) => return tx.send_err(map_decrypt_io_err(err)),
        }
    }
}

/// Maps an I/O error off the `zip` crate's decrypt path. That crate reports an
/// entry method it wasn't built to decode (zstd: the shipped build carries no C
/// zstd) as an `Unsupported`-kind I/O error, which is a method this
/// build can't read rather than an I/O fault on the archive.
fn map_decrypt_io_err(err: std::io::Error) -> ArchiveError {
    if err.kind() == std::io::ErrorKind::Unsupported {
        ArchiveError::Unsupported(err.to_string())
    } else {
        ArchiveError::from(err)
    }
}

/// Maps a `zip`-crate error (from the decrypt path only) to a typed
/// [`ArchiveError`]. A wrong password is the headline case; the rest are
/// structural. The "password required" sentinel can't occur here (we only call
/// `by_index_decrypt` WITH a password), so it isn't matched — avoiding a
/// message-string comparison.
fn map_zip_err(err: ZipError) -> ArchiveError {
    match err {
        ZipError::InvalidPassword => ArchiveError::WrongPassword,
        ZipError::UnsupportedArchive(msg) => ArchiveError::Unsupported(msg.to_string()),
        ZipError::CompressionMethodNotSupported(id) => ArchiveError::Unsupported(format!("compression method {id}")),
        ZipError::FileNotFound => ArchiveError::NotFound(String::new()),
        ZipError::InvalidArchive(msg) => ArchiveError::Corrupt(msg.to_string()),
        ZipError::Io(io) => map_decrypt_io_err(io),
        // `ZipError` is `#[non_exhaustive]`; any future variant is a structural
        // fault on the path being read.
        other => ArchiveError::Corrupt(other.to_string()),
    }
}

#[cfg(test)]
#[path = "zip_times_test.rs"]
mod zip_times_test;
