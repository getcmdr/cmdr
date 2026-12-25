//! Seedless 7z generation into a local seekable file.
//!
//! A 7z can't be streamed: its start header holds the offset, size, and CRC of
//! the header written LAST, so `sevenz-rust2`'s `ArchiveWriter` needs `Write +
//! Seek`. The producer therefore writes a local file (the spool), which the
//! pipeline then uploads and publishes like any spooled zip
//! (`fresh_compress::produce_via_spool`).
//!
//! One SOLID block holds every entry, in plan order: the best ratio, one AES IV
//! for the content, and the remote feeds consumed in the order the feed task
//! sends them. Folders and empty files ride the block as stream-less entries
//! whose readers yield nothing. Content methods are `[AES, LZMA2]`: the writer
//! applies them from the LAST (nearest the data) to the first, so the data is
//! compressed, then encrypted (`sevenz-rust2` 0.25 `writer.rs::create_writer`,
//! verified by `an_encrypted_7z_is_still_compressed`, 2026-11-28).
//!
//! ❌ Never `{:?}` an `AesEncoderOptions` or a `Password`: their derived `Debug`
//! prints the password bytes.

use std::cell::RefCell;
use std::fs::File;
use std::io::{BufWriter, Cursor, Read, Take};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use sevenz_rust2::encoder_options::{AesEncoderOptions, Lzma2Options};
use sevenz_rust2::{ArchiveEntry, ArchiveWriter, EncoderConfiguration, NtTime, Password, SourceReader};

use super::super::types::ArchivePassword;
use super::fresh_growth::Growth;
use super::fresh_plan::PlannedEntry;
use super::fresh_zip::{
    FreshZipCancellation, FreshZipEntry, FreshZipError, FreshZipProgress, FreshZipProgressObserver, FreshZipSource,
    RemoteZipSource,
};

/// 7-Zip's own key-derivation strength (2^19 SHA-256 rounds). The crate's
/// default, 2^8, is far weaker than any 7-Zip-made archive.
const AES_CYCLES_POWER: u8 = 19;

/// p7zip's flag that the high 16 bits of a 7z entry's attributes carry a Unix
/// mode; Cmdr's reader decodes exactly this (`cmdr-archive` `read/sevenz.rs`).
const UNIX_EXTENSION: u32 = 0x8000;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;

/// What a 7z is written with, beyond its entries.
pub(super) struct SevenZOptions<'a> {
    /// LZMA2 preset, clamped to 1..=9; `None` is six.
    pub(super) level: Option<i64>,
    pub(super) password: Option<&'a ArchivePassword>,
    /// Encrypts the header too, so names need the password. Only with one.
    pub(super) encrypt_filenames: bool,
}

/// Writes `entries` as a 7z at `out` (created new), and returns its size.
///
/// Blocking: the caller runs it off the async runtime. Progress and pause ride
/// `progress` after every source read, as in the zip producer; cancellation is
/// checked at each read. A failure leaves a partial file at `out` for the caller
/// to remove.
pub(super) fn produce_7z(
    entries: Vec<FreshZipEntry>,
    options: &SevenZOptions<'_>,
    out: &Path,
    cancellation: &FreshZipCancellation,
    progress: Option<FreshZipProgressObserver>,
) -> Result<u64, FreshZipError> {
    let file = cmdr_fs::disk::create_new(out).map_err(|error| FreshZipError::Zip(error.to_string()))?;
    let mut writer = ArchiveWriter::new(BufWriter::new(file)).map_err(map_7z)?;
    let lzma2 = lzma2_options(options.level);
    let methods = match options.password {
        Some(password) => vec![aes_options(password).into(), lzma2],
        None => vec![lzma2],
    };
    writer.set_content_methods(methods);
    // Without an AES method the writer leaves the header plain whatever this says.
    writer.set_encrypt_header(options.password.is_some() && options.encrypt_filenames);

    let tally = Rc::new(RefCell::new(Tally::default()));
    let mut archive_entries = Vec::with_capacity(entries.len());
    let mut readers = Vec::with_capacity(entries.len());
    let mut streamed = false;
    for entry in entries {
        streamed |= !entry.is_directory && entry.size > 0;
        archive_entries.push(archive_entry(&entry));
        readers.push(SourceReader::new(EntryReader::new(
            entry,
            Rc::clone(&tally),
            cancellation.clone(),
            progress.clone(),
        )));
    }
    let pushed = if streamed {
        writer
            .push_archive_entries(archive_entries, readers)
            .map(|_| ())
            .map_err(map_7z)
    } else {
        // Nothing to compress: a solid block of no bytes isn't a block. Each
        // empty entry still opens its source, so one that grew since the plan is noted.
        push_each_empty(&mut writer, archive_entries, readers)
    };
    // A reader's own stop is the cause; the writer only words it as I/O.
    if let Some(stop) = tally.borrow_mut().stop.take() {
        return Err(stop);
    }
    pushed?;
    if cancellation.is_requested() {
        return Err(FreshZipError::Cancelled);
    }
    // The writer encrypts the header with whatever AES options it holds at
    // `finish`; fresh ones give it its own salt and IV, as 7-Zip does, instead of
    // reusing the content's.
    if let Some(password) = options.password.filter(|_| options.encrypt_filenames) {
        writer.set_content_methods(vec![aes_options(password).into(), lzma2_options(options.level)]);
    }
    let output = writer.finish().map_err(|error| FreshZipError::Zip(error.to_string()))?;
    let file = output
        .into_inner()
        .map_err(|error| FreshZipError::Zip(error.error().to_string()))?;
    file.sync_all().map_err(|error| FreshZipError::Zip(error.to_string()))?;
    let written = file
        .metadata()
        .map_err(|error| FreshZipError::Zip(error.to_string()))?
        .len();
    Ok(written)
}

fn push_each_empty(
    writer: &mut ArchiveWriter<BufWriter<File>>,
    entries: Vec<ArchiveEntry>,
    readers: Vec<SourceReader<EntryReader>>,
) -> Result<(), FreshZipError> {
    for (entry, mut reader) in entries.into_iter().zip(readers) {
        let mut sink = [0u8; 1];
        // An empty source reads 0 at once; anything else is the reader's stop.
        if reader.read(&mut sink).is_err() {
            return Err(FreshZipError::Cancelled);
        }
        writer.push_archive_entry(entry, None::<&[u8]>).map_err(map_7z)?;
    }
    Ok(())
}

/// AES-256 with a fresh random salt and IV, at 7-Zip's key-derivation strength.
///
/// ❗ `sevenz-rust2`'s `Password` is a plain UTF-16 `Vec<u8>` it never wipes, held
/// by the writer until it drops when `produce_7z` returns: the one copy of the
/// password outside a `Zeroizing` buffer on the Rust side.
fn aes_options(password: &ArchivePassword) -> AesEncoderOptions {
    let mut aes = AesEncoderOptions::new(Password::new(password.expose()));
    aes.num_cycles_power = AES_CYCLES_POWER;
    aes
}

fn lzma2_options(level: Option<i64>) -> EncoderConfiguration {
    Lzma2Options::from_level(clamped_level(level)).into()
}

fn clamped_level(level: Option<i64>) -> u32 {
    // The clamp makes the cast lossless.
    level.map_or(6, |value| value.clamp(1, 9)) as u32
}

/// How this writer spells a planned entry's name: a 7z marks a folder with a flag,
/// ❌ not with the trailing slash the plan carries for a zip.
pub(super) fn entry_name(planned: &str) -> &str {
    planned.trim_end_matches('/')
}

/// What reading back the header of `entries`' 7z charges against
/// `ArchiveIndex::MAX_7Z_HEADER_BYTES`: the header this writer writes, plus what
/// `sevenz-rust2` allocates to parse it (0.28 `reader.rs`, every `HeaderLimits` charge
/// that grows with the entries, for one solid block).
///
/// The item and path limits don't cover it: a path counts about four times over here
/// (UTF-16 in the header, then decoded), so 2,000,000 files with 134-byte paths, which
/// both limits take, need some 1.1 GB.
///
/// ❗ It leaves out the few hundred bytes that don't grow with the entries, so it's never
/// over what the reader charges and never refuses a 7z Cmdr could open. A charge that
/// changes in a crate update fails
/// `the_header_estimate_is_what_the_reader_charges_and_never_more`.
pub(super) fn header_bytes(entries: &[PlannedEntry]) -> usize {
    let bit_set = |bits: usize| bits.div_ceil(usize::BITS as usize) * size_of::<usize>();
    let count = entries.len();
    let (mut names, mut streams, mut with_attributes, mut empty_files) = (0, 0, 0, 0);
    // A stream's size, one to nine bytes; the block's last one isn't written.
    let (mut sizes, mut last_size) = (0, 0);
    for entry in entries {
        let name = entry_name(&entry.name);
        // The header's UTF-16 with its terminator, then the decoded name.
        names += 2 * (name.encode_utf16().count() + 1) + name.len();
        if entry.is_directory || entry.unix_mode.is_some() {
            with_attributes += 1;
        }
        if entry.is_directory {
            continue;
        }
        if entry.size == 0 {
            empty_files += 1;
            continue;
        }
        streams += 1;
        last_size = variable_length(entry.size);
        sizes += last_size;
    }
    let empty = count - streams;

    // The rest of the header: a CRC a stream, a time an entry, and the attributes.
    let mut header = sizes - last_size + 4 * streams + 8 * count + 4 * with_attributes;
    // What parsing allocates: the entries, the block each is in, and which have a time.
    let mut parsed = count * (size_of::<ArchiveEntry>() + size_of::<Option<usize>>()) + bit_set(count);
    if with_attributes > 0 {
        parsed += bit_set(count);
        header += if with_attributes < count { count.div_ceil(8) } else { 0 };
    }
    // A stream's size and CRC, and which have one.
    parsed += streams * 2 * size_of::<u64>() + bit_set(streams);
    if streams > 1 {
        // The CRCs as read, before they're matched to their streams.
        parsed += streams * size_of::<u64>() + bit_set(streams);
    }
    if empty > 0 {
        header += count.div_ceil(8);
        parsed += bit_set(count);
    }
    if empty_files > 0 {
        header += empty.div_ceil(8);
        parsed += bit_set(empty);
    }
    names + header + parsed
}

/// What reading back the header of `entries`' 7z may take, for an archive past the limit
/// [`header_bytes`] is held to. The estimate is a few hundred bytes short, and the header's own
/// decoder takes some as well.
pub(super) fn memory_to_read_back_kib(entries: &[PlannedEntry]) -> usize {
    const DECODER_KIB: usize = 64 * 1024;
    header_bytes(entries) / 1024 + DECODER_KIB
}

/// How many bytes a 7z spends on `value`: seven bits a byte, up to nine bytes.
fn variable_length(value: u64) -> usize {
    (1..9).find(|bytes| value < 1 << (7 * bytes)).unwrap_or(9)
}

fn archive_entry(entry: &FreshZipEntry) -> ArchiveEntry {
    let name = entry_name(&entry.name);
    let mut archive_entry = if entry.is_directory {
        ArchiveEntry::new_directory(name)
    } else {
        let mut file = ArchiveEntry::new_file(name);
        // A stream-less file is an empty one; its reader must yield nothing.
        file.has_stream = entry.size > 0;
        file
    };
    // A source with no mtime is dated now, as in a zip.
    let modified = entry.modified.unwrap_or_else(crate::rt::wall_now);
    if let Ok(time) = NtTime::try_from(modified) {
        archive_entry.has_last_modified_date = true;
        archive_entry.last_modified_date = time;
    }
    let directory = if entry.is_directory {
        FILE_ATTRIBUTE_DIRECTORY
    } else {
        0
    };
    if let Some(mode) = entry.unix_mode {
        archive_entry.has_windows_attributes = true;
        archive_entry.windows_attributes = ((mode & 0xFFFF) << 16) | UNIX_EXTENSION | directory;
    } else if entry.is_directory {
        archive_entry.has_windows_attributes = true;
        archive_entry.windows_attributes = directory;
    }
    archive_entry
}

/// Shared by every entry's reader on the producer thread: the progress
/// boundary, and the first reason any reader stopped.
// DEFAULT-OK: a run that has read nothing yet has done no entries and no bytes,
// and nothing has stopped it.
#[derive(Default)]
struct Tally {
    entries_done: usize,
    source_bytes_done: u64,
    stop: Option<FreshZipError>,
}

enum Source {
    /// A local file, opened at its first read.
    Pending(PathBuf),
    Local(Take<File>),
    Bytes(Cursor<Vec<u8>>),
    Remote {
        source: RemoteZipSource,
        chunk: Cursor<Vec<u8>>,
    },
    /// A folder: nothing to read.
    Nothing,
}

/// One entry's bytes, read lazily, counted against the plan, and reported.
struct EntryReader {
    name: String,
    expected: u64,
    actual: u64,
    source: Source,
    growth: Growth,
    finished: bool,
    tally: Rc<RefCell<Tally>>,
    cancellation: FreshZipCancellation,
    progress: Option<FreshZipProgressObserver>,
}

impl EntryReader {
    fn new(
        entry: FreshZipEntry,
        tally: Rc<RefCell<Tally>>,
        cancellation: FreshZipCancellation,
        progress: Option<FreshZipProgressObserver>,
    ) -> Self {
        let source = if entry.is_directory {
            // A folder's local path only ever fed a zip's sidecar.
            Source::Nothing
        } else {
            match entry.source {
                FreshZipSource::Local(path) | FreshZipSource::LocalWithoutSidecar(path) => Source::Pending(path),
                FreshZipSource::Bytes(bytes) => Source::Bytes(Cursor::new(bytes)),
                FreshZipSource::Remote(source) => Source::Remote {
                    source,
                    chunk: Cursor::new(Vec::new()),
                },
            }
        };
        Self {
            name: entry.name,
            expected: entry.size,
            actual: 0,
            source,
            growth: entry.growth,
            finished: false,
            tally,
            cancellation,
            progress,
        }
    }

    /// Records why the block must stop and hands the writer an I/O error.
    fn stop(&self, reason: FreshZipError) -> std::io::Error {
        let mut tally = self.tally.borrow_mut();
        if tally.stop.is_none() {
            tally.stop = Some(reason);
        }
        // `Other`, ❌ never `Interrupted`: a `Read` loop retries that one.
        std::io::Error::other("fresh 7z producer stopped")
    }

    fn read_source(&mut self, buf: &mut [u8]) -> Result<usize, FreshZipError> {
        let source_error = |name: &str, error: std::io::Error| FreshZipError::Source {
            entry: name.to_string(),
            message: error.to_string(),
        };
        if let Source::Pending(path) = &self.source {
            let file = cmdr_fs::disk::open(path).map_err(|error| source_error(&self.name, error))?;
            // The planned bytes and no more: a live log may never come to an end.
            self.source = Source::Local(file.take(self.expected));
        }
        match &mut self.source {
            Source::Pending(_) | Source::Nothing => Ok(0),
            Source::Local(file) => {
                let count = file.read(buf).map_err(|error| source_error(&self.name, error))?;
                if count == 0 && self.actual == self.expected {
                    self.growth.check_local(&self.name, file.get_mut())?;
                }
                Ok(count)
            }
            Source::Bytes(bytes) => bytes.read(buf).map_err(|error| source_error(&self.name, error)),
            Source::Remote { source, chunk } => {
                // An empty chunk is no bytes, ❌ never the end: only `Complete` is.
                while chunk.position() as usize >= chunk.get_ref().len() {
                    match source.recv_blocking(&self.cancellation)? {
                        Some(bytes) => *chunk = Cursor::new(bytes),
                        None => return Ok(0),
                    }
                }
                chunk.read(buf).map_err(|error| source_error(&self.name, error))
            }
        }
    }

    /// Reports one boundary; `true` when the observer asks the producer to stop.
    fn report(&self) -> bool {
        let Some(observer) = &self.progress else {
            return false;
        };
        let tick = {
            let tally = self.tally.borrow();
            FreshZipProgress {
                entries_done: tally.entries_done,
                source_bytes_done: tally.source_bytes_done,
            }
        };
        // Outside the borrow: the observer parks here while the op is paused.
        observer(tick)
    }
}

impl Read for EntryReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.finished {
            return Ok(0);
        }
        if self.cancellation.is_requested() {
            return Err(self.stop(FreshZipError::Cancelled));
        }
        let count = match self.read_source(buf) {
            Ok(count) => count,
            Err(reason) => return Err(self.stop(reason)),
        };
        self.actual += count as u64;
        if self.actual > self.expected || (count == 0 && self.actual != self.expected) {
            return Err(self.stop(FreshZipError::CountMismatch {
                entry: self.name.clone(),
                expected: self.expected,
                actual: self.actual,
            }));
        }
        {
            let mut tally = self.tally.borrow_mut();
            if count == 0 {
                self.finished = true;
                tally.entries_done += 1;
            } else {
                tally.source_bytes_done += count as u64;
            }
        }
        if self.report() {
            return Err(self.stop(FreshZipError::Cancelled));
        }
        Ok(count)
    }
}

fn map_7z(error: sevenz_rust2::Error) -> FreshZipError {
    FreshZipError::Zip(error.to_string())
}

#[cfg(test)]
#[path = "fresh_7z_tests.rs"]
mod tests;
