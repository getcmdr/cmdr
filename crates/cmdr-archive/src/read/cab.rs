//! Windows cabinet files (`.cab`), read-only: a directory walk to index, then a
//! folder decoded from its start per read.
//!
//! A cabinet is a header, its folders, its files, then each folder's data blocks
//! (the records are parsed sans-IO in [`super::cab_header`]). A FOLDER is one
//! compressed stream: its files are byte ranges of what its blocks decode to,
//! and MSZIP's history, LZX's, and Quantum's all carry from block to block. So
//! there's no reading a file on its own: a read decodes the file's folder from
//! the start up to the file, and the format is sequential
//! ([`ArchiveFormat::is_sequential`](super::format::ArchiveFormat::is_sequential)
//! is `true`). Folders are independent of each other, which is what the one-pass
//! extract ([`stream_subtree`]) uses: it decodes each folder it needs once, in
//! file order. Most cabinets hold a single folder.
//!
//! The directory (header, folders, files) is read through a 64 KiB
//! [`ReadWindow`], so a remote cabinet's index usually costs one ranged read.
//! Names decode once the walk has seen every file, so a cabinet's names read in
//! one encoding, then every name goes through the shared sanitizer.
//!
//! Multi-cabinet sets (a folder split across `.cab` files) are out of scope: a
//! cabinet lists everything it holds, and a file whose bytes start or go on in
//! another cabinet reads as typed `Unsupported`.

use std::collections::{BTreeMap, HashMap};
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::sync::Arc;

use cmdr_fs::rt::Runtime;
use jiff::tz::TimeZone;

use super::cab_codec::{self, Block, Blocks, DataFault};
use super::cab_header::{self, ATTR_NAME_IS_UTF, CabFile, CabFolder, FolderCompression, FolderRef, HeaderError, Step};
use super::error::ArchiveError;
use super::extract::{Delivery, SubtreeMember, SubtreeTx};
use super::name_decode::{UndecodedName, decode_names};
use super::name_encoding::ByteEncoding;
use super::raw::RawEntry;
use super::reader::{ArchiveEntryReader, discard, pump_chunks, pump_read};
use super::source::{ArchiveByteSource, ReadWindow, SourceReader};
use super::zip_times::{dos_wall_clock, wall_clock_to_unix};

/// How much the directory walk reads at a time: a typical cabinet's whole
/// directory.
const DIRECTORY_WINDOW: usize = 64 * 1024;

/// How much the data-block header walk ([`Blocks::decoded_len`]) reads at a
/// time. A block's stored bytes sit between two headers, so a big window would
/// read the folder's data along with them; a small one still covers several
/// headers of well-compressed blocks.
const BLOCK_HEADER_WINDOW: usize = 4 * 1024;

/// How much a folder decode reads from the source at a time.
const DATA_READ: usize = 64 * 1024;

/// One file's read handle: which folder its bytes are in, and where.
#[derive(Debug, Clone, Copy)]
pub(super) struct CabMember {
    folder: u16,
    /// Where the file starts in its folder's decoded stream.
    offset: u32,
    size: u32,
    /// Its folder starts in a previous cabinet, or the file goes on in the next:
    /// this cabinet alone can't produce its bytes.
    continued: bool,
}

/// What every read needs from the cabinet beyond one file's handle.
#[derive(Debug, Clone)]
pub(super) struct CabLayout {
    folders: Arc<[CabFolder]>,
    /// The reserve bytes in each data block's header.
    data_reserve: u8,
}

impl CabLayout {
    /// The folder `member`'s bytes are in, or why this reader can't produce them.
    fn readable_folder(&self, member: &CabMember) -> Result<CabFolder, ArchiveError> {
        if member.continued {
            return Err(ArchiveError::Unsupported(
                "a file continued across a multi-cabinet set".to_string(),
            ));
        }
        let folder = self
            .folders
            .get(usize::from(member.folder))
            .copied()
            .ok_or_else(|| ArchiveError::Corrupt("a file names a folder the cabinet doesn't have".to_string()))?;
        if let FolderCompression::Unsupported(type_compress) = folder.compression {
            return Err(ArchiveError::Unsupported(format!(
                "cabinet compression type 0x{type_compress:04x}"
            )));
        }
        Ok(folder)
    }
}

/// The cabinet entry store: each file's read handle by its sanitized inner path.
pub(super) struct CabStore {
    layout: CabLayout,
    members: HashMap<Arc<str>, CabMember>,
}

impl CabStore {
    pub(super) fn new(layout: CabLayout, members: HashMap<Arc<str>, CabMember>) -> Self {
        Self { layout, members }
    }

    /// `inner`'s folder and its offset in that folder's decoded stream: the
    /// one-pass producer decodes folder by folder, each file by its offset.
    pub(super) fn stream_position(&self, inner: &str) -> Option<(u16, u32)> {
        self.members.get(inner).map(|member| (member.folder, member.offset))
    }

    /// Opens a streaming reader over the file at `inner`: its folder decoded from
    /// the start, the bytes before the file discarded. A file this cabinet can't
    /// produce alone, or one in a folder of an unknown compression, fails here,
    /// before the reader exists.
    pub(super) fn open_read(
        &self,
        inner: &str,
        total: u64,
        source: Arc<dyn ArchiveByteSource>,
        runtime: &Runtime,
    ) -> Result<ArchiveEntryReader, ArchiveError> {
        let member = *self
            .members
            .get(inner)
            .ok_or_else(|| ArchiveError::NotFound(inner.to_string()))?;
        let folder = self.layout.readable_folder(&member)?;
        let reserve = self.layout.data_reserve;
        Ok(ArchiveEntryReader::spawn_with(runtime, Some(total), move |tx| {
            if member.size == 0 {
                return;
            }
            let opened = open_folder(source, folder, reserve).and_then(|mut stream| {
                // A consumer gone mid-skip ends the read with nothing sent.
                if !skip(&mut stream, u64::from(member.offset), || tx.is_closed())? {
                    return Ok(FileSlice::new(stream, 0));
                }
                Ok(FileSlice::new(stream, member.size))
            });
            match opened {
                Ok(file) => pump_read(file, &tx, None, classify_read_error),
                Err(err) => tx.send_err(classify_read_error(err)),
            }
        }))
    }

    /// What the one-pass producer ([`stream_subtree`]) owns on its blocking
    /// thread: the layout, and each wanted file with its read handle. A wanted
    /// path with no handle (never a file this store holds) is left out.
    pub(super) fn subtree_job(&self, wanted: HashMap<String, SubtreeMember>) -> SubtreeJob {
        let members = wanted
            .into_iter()
            .filter_map(|(path, member)| Some((member, *self.members.get(path.as_str())?)))
            .collect();
        SubtreeJob {
            layout: self.layout.clone(),
            members,
        }
    }
}

/// The one-pass producer's share of the store.
pub(super) struct SubtreeJob {
    layout: CabLayout,
    members: Vec<(SubtreeMember, CabMember)>,
}

/// The one-pass subtree extract: every wanted file, each folder decoded once,
/// its files in the order their bytes come. A file this cabinet can't produce
/// fails the extract before anything decodes, so a copy lands nothing rather
/// than a part. Stops as soon as the consumer leaves.
pub(super) fn stream_subtree(source: Arc<dyn ArchiveByteSource>, job: SubtreeJob, tx: &SubtreeTx) {
    if let Err(err) = stream_folders(&source, job, tx) {
        tx.send_err(err);
    }
}

fn stream_folders(source: &Arc<dyn ArchiveByteSource>, job: SubtreeJob, tx: &SubtreeTx) -> Result<(), ArchiveError> {
    let SubtreeJob { layout, members } = job;
    let mut by_folder: BTreeMap<u16, (CabFolder, Vec<(SubtreeMember, CabMember)>)> = BTreeMap::new();
    for (member, handle) in members {
        let folder = layout.readable_folder(&handle)?;
        by_folder
            .entry(handle.folder)
            .or_insert_with(|| (folder, Vec::new()))
            .1
            .push((member, handle));
    }
    for (folder, mut files) in by_folder.into_values() {
        files.sort_by_key(|(_, handle)| (handle.offset, handle.size));
        let mut stream: Option<Box<dyn Read + Send>> = None;
        let mut pos = 0u64;
        for (member, handle) in files {
            if handle.size == 0 {
                if !(tx.send_member(member) && tx.send_end()) {
                    return Ok(());
                }
                continue;
            }
            let start = u64::from(handle.offset);
            // Files don't overlap in a cabinet anyone wrote, but a hostile one may
            // point two at the same bytes: decode the folder again from its start.
            let reader = match stream {
                Some(ref mut reader) if start >= pos => reader,
                _ => {
                    pos = 0;
                    let opened = open_folder(Arc::clone(source), folder, layout.data_reserve);
                    stream.insert(opened.map_err(classify_read_error)?)
                }
            };
            // The bytes in between are nobody's: dropped, pulsing per chunk.
            if !skip(reader, start - pos, || !tx.pulse()).map_err(classify_read_error)? {
                return Ok(());
            }
            if !tx.send_member(member) {
                return Ok(());
            }
            let mut file = FileSlice::new(&mut *reader, handle.size);
            pump_chunks(&mut file, None, |chunk| tx.send_chunk(chunk), classify_read_error)?;
            let going = match tx.delivery() {
                Delivery::Gone => false,
                // Let go of: a folder is one compressed stream, so its rest is
                // decoded and dropped to reach the next file.
                Delivery::Released => discard(&mut file, || !tx.pulse()).map_err(classify_read_error)?,
                // Each data block's checksum was checked as it decoded.
                Delivery::Whole => tx.send_end(),
            };
            if !going {
                return Ok(());
            }
            pos = start + u64::from(handle.size);
        }
    }
    Ok(())
}

/// Parses a cabinet's directory into the format-neutral entry list. DOS times
/// read as the machine's local wall clock, as the writer wrote them.
pub(super) fn parse(source: &dyn ArchiveByteSource) -> Result<(Vec<(RawEntry, CabMember)>, CabLayout), ArchiveError> {
    parse_in(source, &TimeZone::system())
}

/// [`parse`] with the zone a DOS time is read in, so tests don't depend on the
/// machine's.
pub(super) fn parse_in(
    source: &dyn ArchiveByteSource,
    zone: &TimeZone,
) -> Result<(Vec<(RawEntry, CabMember)>, CabLayout), ArchiveError> {
    // Fewer bytes than a signature: not a cabinet, rather than a cut-off one.
    if source.size() < 4 {
        return Err(ArchiveError::NotAnArchive);
    }
    let mut window = ReadWindow::new(source, DIRECTORY_WINDOW);
    let header = record(&mut window, 0, cab_header::parse_header)?;

    let mut folders = Vec::with_capacity(usize::from(header.folder_count));
    let mut offset = header.len as u64;
    for _ in 0..header.folder_count {
        folders.push(record(&mut window, offset, |bytes| {
            Ok(cab_header::parse_folder(bytes, header.folder_reserve))
        })?);
        offset += cab_header::folder_len(header.folder_reserve) as u64;
    }

    let mut files: Vec<CabFile> = Vec::with_capacity(usize::from(header.file_count));
    let mut offset = u64::from(header.files_offset);
    for _ in 0..header.file_count {
        let file = record(&mut window, offset, cab_header::parse_file)?;
        offset += file.len as u64;
        files.push(file);
    }

    let continuity = Continuity::of(&files, header.folder_count);
    let mut entries = files
        .iter()
        .map(|file| entry(file, &continuity, zone))
        .collect::<Result<Vec<_>, _>>()?;
    decode_file_names(files, &mut entries)?;
    let layout = CabLayout {
        folders: folders.into(),
        data_reserve: header.data_reserve,
    };
    Ok((entries, layout))
}

/// Gives each of `entries` its name out of `files`, which are in the same order: as
/// UTF-8 where the file says it is, or when every file that doesn't say so is;
/// else in the one code page the rest share, as the writer's Windows had one.
///
/// A file that says UTF-8 and isn't goes with the rest: gcab flags every name
/// outside ASCII, whatever its bytes are.
fn decode_file_names(files: Vec<CabFile>, entries: &mut [(RawEntry, CabMember)]) -> Result<(), ArchiveError> {
    let says_utf8 = |file: &CabFile| file.attributes & ATTR_NAME_IS_UTF != 0;
    let is_utf8 = |file: &CabFile| std::str::from_utf8(&file.name).is_ok();
    let others_are_utf8 = files.iter().all(|file| says_utf8(file) || is_utf8(file));
    let mut undecoded = Vec::new();
    for (index, file) in files.into_iter().enumerate() {
        if is_utf8(&file) && (says_utf8(&file) || others_are_utf8) {
            entries[index].0.name = ByteEncoding::Utf8.decode(&file.name);
        } else {
            undecoded.push(UndecodedName {
                entry: index,
                bytes: file.name,
            });
        }
    }
    decode_names(entries, &undecoded)
}

/// One record at `offset`, read through the window until `parse` has the bytes
/// it needs.
fn record<T>(
    window: &mut ReadWindow<'_>,
    offset: u64,
    mut parse: impl FnMut(&[u8]) -> Result<Step<T>, HeaderError>,
) -> Result<T, ArchiveError> {
    let mut want = 64;
    loop {
        let bytes = window.view(offset, want)?;
        let short = bytes.len() < want;
        match parse(bytes) {
            Ok(Step::Record(record)) => return Ok(record),
            Ok(Step::NeedBytes(_)) if short => {
                return Err(ArchiveError::Corrupt(
                    "cabinet directory cut off by the end of the file".to_string(),
                ));
            }
            Ok(Step::NeedBytes(n)) => want = n,
            Err(HeaderError::NotCab) => return Err(ArchiveError::NotAnArchive),
            Err(err @ HeaderError::UnsupportedVersion { .. }) => {
                return Err(ArchiveError::Unsupported(err.to_string()));
            }
            Err(err @ HeaderError::Invalid(_)) => return Err(ArchiveError::Corrupt(err.to_string())),
        }
    }
}

/// Which folders run on into another cabinet, from the files that say so: the
/// first starts in the previous cabinet when a file is continued from there,
/// and the last goes on in the next when a file is continued to there.
struct Continuity {
    folder_count: u16,
    first_from_previous: bool,
}

impl Continuity {
    fn of(files: &[CabFile], folder_count: u16) -> Self {
        Self {
            folder_count,
            first_from_previous: files
                .iter()
                .any(|file| matches!(file.folder, FolderRef::ContinuedFromPrevious | FolderRef::ContinuedBoth)),
        }
    }

    /// The folder index a file's bytes are in, and whether this cabinet can't
    /// produce them alone. A file in the last folder that isn't itself continued
    /// lies before the split, so it reads.
    fn place(&self, folder: FolderRef) -> Result<(u16, bool), ArchiveError> {
        let missing = || ArchiveError::Corrupt("a file names a folder the cabinet doesn't have".to_string());
        let last = self.folder_count.checked_sub(1).ok_or_else(missing)?;
        match folder {
            FolderRef::Index(index) if index <= last => Ok((index, index == 0 && self.first_from_previous)),
            FolderRef::Index(_) => Err(missing()),
            FolderRef::ContinuedFromPrevious | FolderRef::ContinuedBoth => Ok((0, true)),
            FolderRef::ContinuedToNext => Ok((last, true)),
        }
    }
}

/// The parsed file as a format-neutral entry plus its read handle.
fn entry(file: &CabFile, continuity: &Continuity, zone: &TimeZone) -> Result<(RawEntry, CabMember), ArchiveError> {
    let (folder, continued) = continuity.place(file.folder)?;
    let raw = RawEntry {
        // `decode_file_names` fills it in. `\` between folders: the sanitizer
        // splits on it after decoding, so a Shift_JIS trail byte (`表` is `95 5C`)
        // never cuts a name.
        name: String::new(),
        is_dir: false,
        is_symlink: false,
        size: Some(u64::from(file.size)),
        // A file has no compressed size of its own: it's a range of its folder's
        // one stream.
        compressed_size: 0,
        modified: dos_wall_clock(file.date, file.time).and_then(|wall| wall_clock_to_unix(wall, zone)),
        // A cabinet has no encryption.
        encrypted: false,
        // Only DOS attributes (read-only, hidden, …), which aren't a mode.
        mode: None,
        xattrs: Vec::new(),
        sidecar_xattrs: None,
    };
    let member = CabMember {
        folder,
        offset: file.folder_offset,
        size: file.size,
        continued,
    };
    Ok((raw, member))
}

/// A reader over the decoded stream of `folder`.
fn open_folder(source: Arc<dyn ArchiveByteSource>, folder: CabFolder, reserve: u8) -> io::Result<Box<dyn Read + Send>> {
    cab_codec::open(folder.compression, Box::new(FolderBlocks::new(source, folder, reserve)))
}

/// A folder's data blocks, read in order from where its first one starts, each
/// checked against its recorded checksum.
struct FolderBlocks {
    source: Arc<dyn ArchiveByteSource>,
    data: BufReader<SourceReader>,
    start: u64,
    count: u16,
    left: u16,
    reserve: u8,
}

impl FolderBlocks {
    fn new(source: Arc<dyn ArchiveByteSource>, folder: CabFolder, reserve: u8) -> Self {
        let start = u64::from(folder.data_offset);
        let mut cursor = SourceReader::new(Arc::clone(&source));
        // A seek to a non-negative offset only moves the cursor.
        let _ = cursor.seek(SeekFrom::Start(start));
        Self {
            source,
            data: BufReader::with_capacity(DATA_READ, cursor),
            start,
            count: folder.block_count,
            left: folder.block_count,
            reserve,
        }
    }
}

impl Blocks for FolderBlocks {
    fn next_block(&mut self) -> io::Result<Option<Block>> {
        if self.left == 0 {
            return Ok(None);
        }
        let mut header = vec![0; cab_header::data_header_len(self.reserve)];
        read_whole(&mut self.data, &mut header)?;
        let Step::Record(block) = cab_header::parse_data_block(&header, self.reserve) else {
            return Err(DataFault::Truncated.into());
        };
        let mut data = vec![0; usize::from(block.compressed_len)];
        read_whole(&mut self.data, &mut data)?;
        if block.checksum != 0 && cab_header::data_checksum(&header, &data) != block.checksum {
            return Err(DataFault::Checksum.into());
        }
        self.left -= 1;
        // A block that goes on in the next cabinet ends what this one holds.
        if block.uncompressed_len == 0 {
            self.left = 0;
            return Ok(None);
        }
        Ok(Some(Block {
            data,
            uncompressed_len: block.uncompressed_len,
        }))
    }

    fn decoded_len(&mut self) -> io::Result<u64> {
        let mut window = ReadWindow::new(self.source.as_ref(), BLOCK_HEADER_WINDOW);
        let header_len = cab_header::data_header_len(self.reserve);
        let (mut offset, mut total) = (self.start, 0u64);
        for _ in 0..self.count {
            let Step::Record(block) = cab_header::parse_data_block(window.view(offset, header_len)?, self.reserve)
            else {
                return Err(DataFault::Truncated.into());
            };
            if block.uncompressed_len == 0 {
                break;
            }
            total += u64::from(block.uncompressed_len);
            offset += (header_len + usize::from(block.compressed_len)) as u64;
        }
        Ok(total)
    }
}

/// Fills `buf` from `reader`, or `Truncated` where the file ends first.
fn read_whole(reader: &mut impl Read, buf: &mut [u8]) -> io::Result<()> {
    reader.read_exact(buf).map_err(|err| match err.kind() {
        io::ErrorKind::UnexpectedEof => DataFault::Truncated.into(),
        _ => err,
    })
}

/// Reads and drops the next `len` decoded bytes, or `FolderTooShort` where the
/// folder ends first, asking `closed` per chunk: `Ok(false)` once it says the
/// consumer is gone.
fn skip(reader: &mut impl Read, len: u64, closed: impl Fn() -> bool) -> io::Result<bool> {
    let mut span = reader.by_ref().take(len);
    if !discard(&mut span, closed)? {
        return Ok(false);
    }
    if span.limit() > 0 {
        return Err(DataFault::FolderTooShort.into());
    }
    Ok(true)
}

/// A file's bytes cut out of its folder's stream: exactly `size` of them, or
/// `FolderTooShort` where the folder ends first.
struct FileSlice<R> {
    inner: R,
    left: u64,
}

impl<R: Read> FileSlice<R> {
    fn new(inner: R, size: u32) -> Self {
        Self {
            inner,
            left: u64::from(size),
        }
    }
}

impl<R: Read> Read for FileSlice<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 {
            return Ok(0);
        }
        let want = buf.len().min(usize::try_from(self.left).unwrap_or(usize::MAX));
        let n = self.inner.read(&mut buf[..want])?;
        if n == 0 {
            return Err(DataFault::FolderTooShort.into());
        }
        self.left -= n as u64;
        Ok(n)
    }
}

/// Types a read failure: damage in the data or a decoder fault is `Corrupt`, an
/// unknown method `Unsupported`, anything else the byte source's
/// (`ArchiveError::from`).
fn classify_read_error(err: io::Error) -> ArchiveError {
    cab_codec::classify(&err).unwrap_or_else(|| ArchiveError::from(err))
}

#[cfg(test)]
#[path = "cab_test.rs"]
mod tests;
