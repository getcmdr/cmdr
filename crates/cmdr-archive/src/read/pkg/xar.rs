//! The contents list of a xar archive: a fixed header, a zlib-compressed XML document, and the
//! heap its offsets count from. The one place that knows xar.
//!
//! Every byte of it is a stranger's: the document's size, its depth, and the number of files
//! are capped, a document type (where an XML bomb hides its entities) is refused, and a name
//! goes to the shared sanitizer like any other archive's.

use std::io::{self, Read};

use flate2::read::ZlibDecoder;
use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::{BytesStart, Event};
use quick_xml::reader::Reader;
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha512};

use super::super::damage::DamagedStream;
use super::super::error::ArchiveError;
use super::super::raw::{MAX_TREE_NODES, PathBudget};
use super::super::source::ArchiveByteSource;

/// The shortest header, which is also the only one anybody writes.
const HEADER: usize = 28;

/// The longest document that's read, packed or not. An Xcode-sized package has some 100 KiB.
const MAX_DOCUMENT: u64 = 64 * 1024 * 1024;

/// How deep the document's elements may nest: a path of 256 folders, and what's in a file's.
const MAX_ELEMENT_DEPTH: usize = 300;

/// One file, folder, or link of the list.
pub(super) struct Item {
    pub(super) path: String,
    pub(super) kind: ItemKind,
    pub(super) modified: Option<i64>,
    pub(super) mode: Option<u32>,
}

pub(super) enum ItemKind {
    Folder,
    File(Stored),
    /// With its target.
    Link(String),
    /// A pipe, a device, or a hard link: nothing a `.pkg` holds.
    Other,
}

/// Where a file's content is, and how to get it.
#[derive(Debug, Clone)]
pub(super) struct Stored {
    /// Where it starts in the heap.
    pub(super) offset: u64,
    /// How many bytes it takes there.
    pub(super) len: u64,
    /// How many it unpacks to.
    pub(super) size: u64,
    pub(super) packing: Packing,
    sum: Option<Sum>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Packing {
    None,
    Zlib,
    Bzip2,
    Xz,
    /// One this build doesn't know.
    Unknown,
}

/// The checksum of a file's unpacked content.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Sum {
    Sha1([u8; 20]),
    Sha256([u8; 32]),
    Sha512([u8; 64]),
}

/// Reads the list, and where the heap starts.
pub(super) fn read_list(source: &dyn ArchiveByteSource) -> Result<(Vec<Item>, u64), ArchiveError> {
    let mut header = [0; HEADER];
    let there = read_up_to(source, 0, &mut header)?;
    if !header[..there].starts_with(crate::boundary::XAR_SIGNATURE) {
        return Err(ArchiveError::NotAnArchive);
    }
    let long = |at: usize| {
        header[at..at + 8]
            .iter()
            .fold(0, |sum, byte| sum << 8 | u64::from(*byte))
    };
    let short = |at: usize| u16::from_be_bytes([header[at], header[at + 1]]);
    let (header_len, version, packed, unpacked) = (short(4), short(6), long(8), long(16));
    if there < HEADER || usize::from(header_len) < HEADER {
        return Err(damaged("the package's header is too short"));
    }
    if version != 1 {
        return Err(ArchiveError::Unsupported(format!("xar version {version}")));
    }
    if packed > MAX_DOCUMENT || unpacked > MAX_DOCUMENT {
        return Err(ArchiveError::TooLarge(format!(
            "a contents list of {} bytes",
            packed.max(unpacked)
        )));
    }
    let start = u64::from(header_len);
    let heap = start + packed;
    if heap > source.size() {
        return Err(damaged("the package ends inside its contents list"));
    }
    // No more than the file holds, so what it claims can't cost memory.
    let mut document = vec![0; usize::try_from(packed).unwrap_or(0)];
    if read_up_to(source, start, &mut document)? < document.len() {
        return Err(damaged("the package ends inside its contents list"));
    }
    let mut text = String::new();
    ZlibDecoder::new(document.as_slice())
        .take(unpacked + 1)
        .read_to_string(&mut text)
        .map_err(|_| damaged("the package's contents list doesn't unpack"))?;
    if text.len() as u64 != unpacked {
        return Err(damaged("the package's contents list isn't as long as it says"));
    }
    drop(document);
    Ok((items(&text)?, heap))
}

fn read_up_to(source: &dyn ArchiveByteSource, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match source.read_at(offset + filled as u64, &mut buf[filled..])? {
            0 => break,
            read => filled += read,
        }
    }
    Ok(filled)
}

fn damaged(what: &str) -> ArchiveError {
    ArchiveError::Corrupt(what.to_string())
}

/// An element of the document, as far as anybody here cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Element {
    Root,
    Toc,
    File,
    Data,
    /// One of a file's own, or its data's, whose text says something.
    Field(Field),
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Name,
    Type,
    Mode,
    Modified,
    Link,
    Offset,
    Len,
    Size,
    Sum(Option<SumKind>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SumKind {
    Sha1,
    Sha256,
    Sha512,
}

impl Element {
    /// What `start` is inside `self`.
    ///
    /// ❗ By where it stands: an extended attribute (`ea`) has a name and an offset of its own,
    /// which aren't the file's.
    fn inside(self, start: &BytesStart<'_>) -> Self {
        let name = start.local_name();
        match (self, name.as_ref()) {
            (Self::Root, "xar") => Self::Root,
            (Self::Root, "toc") => Self::Toc,
            (Self::Toc | Self::File, "file") => Self::File,
            (Self::File, "data") => Self::Data,
            (Self::File, "name") => Self::Field(Field::Name),
            (Self::File, "type") => Self::Field(Field::Type),
            (Self::File, "mode") => Self::Field(Field::Mode),
            (Self::File, "mtime") => Self::Field(Field::Modified),
            (Self::File, "link") => Self::Field(Field::Link),
            (Self::Data, "offset") => Self::Field(Field::Offset),
            (Self::Data, "length") => Self::Field(Field::Len),
            (Self::Data, "size") => Self::Field(Field::Size),
            (Self::Data, "extracted-checksum") => Self::Field(Field::Sum(match style(start).as_deref() {
                Some("sha1" | "SHA1") => Some(SumKind::Sha1),
                Some("sha256" | "SHA256") => Some(SumKind::Sha256),
                Some("sha512" | "SHA512") => Some(SumKind::Sha512),
                _ => None,
            })),
            _ => Self::Other,
        }
    }
}

fn style(start: &BytesStart<'_>) -> Option<String> {
    let mut attributes = start.attributes().flatten();
    let style = attributes.find(|attribute| attribute.key.local_name().as_ref() == "style")?;
    Some(style.value.to_string())
}

/// A file as far as it's been read.
struct Draft {
    /// The folder it's in, by its place in the list.
    folder: Option<usize>,
    name: Option<String>,
    kind: Option<String>,
    link: Option<String>,
    modified: Option<i64>,
    mode: Option<u32>,
    data: Option<Stored>,
}

impl Draft {
    fn in_folder(folder: Option<usize>) -> Self {
        Self {
            folder,
            name: None,
            kind: None,
            link: None,
            modified: None,
            mode: None,
            data: None,
        }
    }

    fn data(&mut self) -> &mut Stored {
        self.data.get_or_insert(Stored {
            offset: 0,
            len: 0,
            size: 0,
            packing: Packing::None,
            sum: None,
        })
    }

    /// Takes what `field` says. Of two that say the same thing, the first counts.
    fn set(&mut self, field: Field, text: String) -> Result<(), ArchiveError> {
        let number = || {
            let number = text.trim().parse::<u64>();
            number.map_err(|_| damaged("the package's contents list has a number that isn't one"))
        };
        match field {
            Field::Name => drop(self.name.get_or_insert(text)),
            Field::Type => drop(self.kind.get_or_insert(text)),
            Field::Link => drop(self.link.get_or_insert(text)),
            // ❌ Never setuid, setgid, or sticky, as for every archive.
            Field::Mode => self.mode = u32::from_str_radix(text.trim(), 8).ok().map(|mode| mode & 0o777),
            Field::Modified => {
                let date = text.trim().parse::<jiff::Timestamp>();
                // `productbuild` writes 1970 for the packages it puts in one: it has no date.
                self.modified = date.ok().map(|date| date.as_second()).filter(|date| *date != 0);
            }
            Field::Offset => self.data().offset = number()?,
            Field::Len => self.data().len = number()?,
            Field::Size => self.data().size = number()?,
            Field::Sum(kind) => self.data().sum = kind.and_then(|kind| Sum::of_hex(kind, text.trim())),
        }
        Ok(())
    }

    fn finished(self, path: String) -> Item {
        let kind = match self.kind.as_deref() {
            Some("directory") => ItemKind::Folder,
            Some("symlink") => ItemKind::Link(self.link.unwrap_or_default()),
            Some("file") | None => ItemKind::File(self.data.unwrap_or(Stored {
                offset: 0,
                len: 0,
                size: 0,
                packing: Packing::None,
                sum: None,
            })),
            Some(_) => ItemKind::Other,
        };
        Item {
            path,
            kind,
            modified: self.modified,
            mode: self.mode.filter(|mode| *mode != 0),
        }
    }
}

/// The items of the document `text`.
fn items(text: &str) -> Result<Vec<Item>, ArchiveError> {
    let malformed = || damaged("the package's contents list isn't readable");
    let mut reader = Reader::from_str(text);
    let mut open: Vec<Element> = Vec::new();
    // The files whose elements are open, innermost last.
    let mut files: Vec<usize> = Vec::new();
    let mut drafts: Vec<Draft> = Vec::new();
    let mut said = String::new();
    loop {
        let event = reader.read_event().map_err(|_| malformed())?;
        match event {
            Event::Start(ref start) | Event::Empty(ref start) => {
                if open.len() >= MAX_ELEMENT_DEPTH {
                    return Err(ArchiveError::TooLarge("a contents list of too many levels".to_string()));
                }
                let around = open.last().copied().unwrap_or(Element::Root);
                let element = around.inside(start);
                let is_empty = matches!(event, Event::Empty(_));
                if element == Element::File {
                    if drafts.len() >= MAX_TREE_NODES {
                        return Err(ArchiveError::TooManyItems { max: MAX_TREE_NODES });
                    }
                    if !is_empty {
                        files.push(drafts.len());
                    }
                    let folder = files.iter().rev().find(|file| **file != drafts.len()).copied();
                    drafts.push(Draft::in_folder(folder));
                }
                if around == Element::Data
                    && start.local_name().as_ref() == "encoding"
                    && let Some(file) = files.last()
                {
                    drafts[*file].data().packing = match style(start).as_deref() {
                        Some("application/octet-stream") | None => Packing::None,
                        // Its name is wrong: the bytes are a zlib stream, without gzip's header.
                        Some("application/x-gzip") => Packing::Zlib,
                        Some("application/x-bzip2") => Packing::Bzip2,
                        Some("application/x-xz") => Packing::Xz,
                        Some(_) => Packing::Unknown,
                    };
                }
                if !is_empty {
                    open.push(element);
                }
                said.clear();
            }
            Event::End(_) => match open.pop().ok_or_else(malformed)? {
                Element::Field(field) => {
                    let file = files.last().ok_or_else(malformed)?;
                    drafts[*file].set(field, std::mem::take(&mut said))?;
                }
                Element::File => drop(files.pop()),
                _ => {}
            },
            Event::Text(text) => said.push_str(&text),
            Event::CData(data) => said.push_str(&data),
            // quick-xml hands over `a&amp;b` in three pieces.
            Event::GeneralRef(reference) => match reference.resolve_char_ref() {
                Ok(Some(letter)) => said.push(letter),
                _ => said.push_str(resolve_predefined_entity(&reference).ok_or_else(malformed)?),
            },
            Event::DocType(_) => return Err(malformed()),
            Event::Decl(_) | Event::PI(_) | Event::Comment(_) => {}
            Event::Eof if open.is_empty() => break,
            Event::Eof => return Err(malformed()),
        }
    }
    placed(drafts)
}

/// `drafts` with their paths, which a file knows only once its folder's name is read.
fn placed(drafts: Vec<Draft>) -> Result<Vec<Item>, ArchiveError> {
    let mut budget = PathBudget::new(super::super::raw::MAX_PATH_BYTES);
    let mut items: Vec<Item> = Vec::with_capacity(drafts.len());
    for mut draft in drafts {
        let name = draft
            .name
            .take()
            .ok_or_else(|| damaged("a file in the package has no name"))?;
        // A folder comes before what's in it, so its path is there.
        let path = match draft.folder.and_then(|folder| items.get(folder)) {
            Some(folder) => {
                budget.take(folder.path.len())?;
                format!("{}/{name}", folder.path)
            }
            None => name,
        };
        budget.take(path.len())?;
        items.push(draft.finished(path));
    }
    Ok(items)
}

impl Sum {
    fn of_hex(kind: SumKind, hex: &str) -> Option<Self> {
        fn bytes<const N: usize>(hex: &str) -> Option<[u8; N]> {
            let mut bytes = [0; N];
            let pairs = hex.as_bytes().chunks(2);
            if hex.len() != N * 2 {
                return None;
            }
            for (byte, pair) in bytes.iter_mut().zip(pairs) {
                *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
            }
            Some(bytes)
        }
        Some(match kind {
            SumKind::Sha1 => Self::Sha1(bytes(hex)?),
            SumKind::Sha256 => Self::Sha256(bytes(hex)?),
            SumKind::Sha512 => Self::Sha512(bytes(hex)?),
        })
    }
}

enum Summing {
    Sha1(Sha1, [u8; 20]),
    Sha256(Sha256, [u8; 32]),
    Sha512(Box<Sha512>, [u8; 64]),
}

/// A file's unpacked content, held to what the list says of it: exactly its size, and its
/// checksum. A wrong one ends in an error, ❌ never in a short file or a wrong one that looks
/// whole.
pub(super) struct Checked<R> {
    inner: R,
    left: u64,
    sum: Option<Summing>,
}

impl<R: Read> Checked<R> {
    pub(super) fn new(inner: R, stored: &Stored) -> Self {
        let sum = stored.sum.clone().map(|sum| match sum {
            Sum::Sha1(want) => Summing::Sha1(Sha1::new(), want),
            Sum::Sha256(want) => Summing::Sha256(Sha256::new(), want),
            Sum::Sha512(want) => Summing::Sha512(Box::new(Sha512::new()), want),
        });
        Self {
            inner,
            left: stored.size,
            sum,
        }
    }
}

impl<R: Read> Read for Checked<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.left == 0 {
            if self.inner.read(&mut [0])? != 0 {
                return Err(DamagedStream::error("a file in the package is longer than it says"));
            }
            let fits = match self.sum.take() {
                None => true,
                Some(Summing::Sha1(sum, want)) => sum.finalize().as_slice() == want,
                Some(Summing::Sha256(sum, want)) => sum.finalize().as_slice() == want,
                Some(Summing::Sha512(sum, want)) => sum.finalize().as_slice() == want,
            };
            return if fits {
                Ok(0)
            } else {
                Err(DamagedStream::error("a file in the package doesn't match its checksum"))
            };
        }
        let want = buf.len().min(usize::try_from(self.left).unwrap_or(usize::MAX));
        let read = self.inner.read(&mut buf[..want])?;
        if read == 0 {
            return Err(DamagedStream::error("a file in the package is shorter than it says"));
        }
        self.left -= read as u64;
        match &mut self.sum {
            None => {}
            Some(Summing::Sha1(sum, _)) => sum.update(&buf[..read]),
            Some(Summing::Sha256(sum, _)) => sum.update(&buf[..read]),
            Some(Summing::Sha512(sum, _)) => sum.update(&buf[..read]),
        }
        Ok(read)
    }
}
