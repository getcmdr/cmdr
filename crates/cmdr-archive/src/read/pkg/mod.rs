//! macOS installer packages (`.pkg`), read-only: a xar archive ([`xar`]) whose files each sit
//! in it on their own, and in it the payloads, each a packed list ([`payload`]) of the files
//! that get installed ([`cpio`]). A payload shows as a folder of those files, as
//! `pkgutil --expand-full` lays them out. An old-style package is a folder already, and never
//! gets here.
//!
//! A payload is one packed stream without a contents list a read could seek by, so listing a
//! package reads all of it, and a file comes out of a payload by unpacking what's before it:
//! the format is sequential.
//!
//! A package's signature isn't checked: what's shown is what's in it, whoever signed it.

mod cpio;
mod extract;
#[cfg(any(test, feature = "fuzzing"))]
mod pack;
mod payload;
mod xar;

use std::collections::HashMap;
use std::io::{BufReader, Read};
use std::sync::Arc;

use cmdr_fs::metadata::Xattr;
use cmdr_fs::rt::Runtime;
use flate2::read::ZlibDecoder;

use super::damage::InputFaults;
use super::error::ArchiveError;
use super::format::{Compression, open_decoder};
use super::link_target::{LinkTarget, MAX_LINK_TARGET_BYTES};
use super::name::MAX_ENTRY_PATH_BYTES;
use super::name_decode::{UndecodedName, decode_names};
use super::raw::{MAX_PATH_BYTES, MAX_TREE_NODES, PathBudget, RawEntry, XattrBudget};
use super::reader::{ArchiveEntryReader, CHUNK_SIZE, discard, pump_read};
use super::source::{ArchiveByteSource, SourceRangeReader};
use crate::apple_double;
use cpio::{Kind, Pieces, Record, Records, Slice};
use payload::Wrapping;
use xar::{Checked, Item, ItemKind, Packing, Stored};

pub(super) use extract::stream_subtree;
#[cfg(feature = "fuzzing")]
pub(crate) use pack::of_parts;

/// A payload as it's read: unpacked, from its start.
type Unpacked = BufReader<Box<dyn Read + Send>>;

/// One file's read handle.
#[derive(Debug, Clone)]
pub(super) struct PkgMember(Place);

/// Where a file's content is.
#[derive(Debug, Clone)]
enum Place {
    /// It sits in the package on its own, `order`th in its list.
    OnItsOwn {
        stored: Stored,
        order: u64,
    },
    InPayload(Packed),
    /// A folder or a link: there's nothing to read.
    Nothing,
}

/// Where a file is inside a payload.
#[derive(Debug, Clone, Copy)]
struct Packed {
    /// Which of [`Contents::payloads`].
    payload: usize,
    /// Where its content starts in the unpacked payload.
    at: u64,
    size: u64,
    pieces: Option<Pieces>,
}

impl Packed {
    /// How much of the unpacked payload it takes up, with what's between its pieces.
    fn len_in_stream(self) -> u64 {
        self.size + self.pieces.map_or(0, |pieces| pieces.between(self.size))
    }
}

/// One payload of the package.
#[derive(Debug, Clone)]
struct Payload {
    stored: Stored,
    wrapping: Wrapping,
}

/// What every read needs from the package beyond one file's handle.
#[derive(Debug, Clone)]
pub(super) struct Contents {
    /// Where the offsets in the package's list count from.
    heap: u64,
    payloads: Arc<[Payload]>,
}

/// The package's entry store: each file's read handle by its sanitized inner path.
pub(super) struct PkgStore {
    contents: Contents,
    members: HashMap<Arc<str>, PkgMember>,
}

/// Reads what the package at `source` holds, all the way into its payloads.
pub(super) fn parse(
    source: &Arc<dyn ArchiveByteSource>,
) -> Result<(Vec<(RawEntry, PkgMember)>, Contents), ArchiveError> {
    parse_in_pieces_of(source, cpio::PIECE)
}

/// [`parse`] with the length of a big file's pieces, so a test's needn't be a gigabyte.
fn parse_in_pieces_of(
    source: &Arc<dyn ArchiveByteSource>,
    piece: u64,
) -> Result<(Vec<(RawEntry, PkgMember)>, Contents), ArchiveError> {
    let (items, heap) = xar::read_list(source.as_ref())?;
    let mut lists = PayloadLists {
        entries: Vec::with_capacity(items.len()),
        undecoded: Vec::new(),
        paths: PathBudget::new(MAX_PATH_BYTES),
        xattrs: XattrBudget::for_archive(),
        seen: 0,
        piece,
    };
    let mut payloads = Vec::new();
    // Files that share bytes are nothing anybody writes, and would let a small package have
    // one payload unpacked thousands of times.
    let mut packed = 0_u64;
    for (order, item) in (0..).zip(items) {
        if let ItemKind::File(stored) = &item.kind
            && payload::is_payload_name(&item.path)
            && stored.packing != Packing::Unknown
            && stored.size > 0
            && let Some(wrapping) = Wrapping::of(content(heap, stored, Arc::clone(source))?)?
        {
            packed = packed.saturating_add(stored.len);
            if packed > source.size() {
                return Err(ArchiveError::Corrupt(
                    "the package's payloads are longer than the package".to_string(),
                ));
            }
            let payload = Payload {
                stored: stored.clone(),
                wrapping,
            };
            if let Some(records) = payload.records(heap, Arc::clone(source))? {
                lists.read(records, &item, payloads.len())?;
                payloads.push(payload);
                continue;
            }
        }
        lists.entries.extend(entry(item, order));
    }
    lists.xattrs.log_dropped();
    decode_names(&mut lists.entries, &lists.undecoded)?;
    let contents = Contents {
        heap,
        payloads: payloads.into(),
    };
    Ok((lists.entries, contents))
}

fn entry(item: Item, order: u64) -> Option<(RawEntry, PkgMember)> {
    let Item {
        path,
        kind,
        modified,
        mode,
    } = item;
    let (is_dir, link, stored) = match kind {
        ItemKind::Folder => (true, None, None),
        ItemKind::File(stored) => (false, None, Some(stored)),
        ItemKind::Link(target) => (false, Some(LinkTarget::of_text(&target)), None),
        ItemKind::Other => return None,
    };
    let entry = RawEntry {
        name: path,
        is_dir,
        link,
        size: Some(stored.as_ref().map_or(0, |stored| stored.size)),
        compressed_size: stored.as_ref().map_or(0, |stored| stored.len),
        modified,
        encrypted: false,
        mode,
        xattrs: Vec::new(),
        sidecar_xattrs: None,
    };
    let place = stored.map_or(Place::Nothing, |stored| Place::OnItsOwn { stored, order });
    Some((entry, PkgMember(place)))
}

/// The package's entries as they're found, and what's left of the limits they share.
struct PayloadLists {
    entries: Vec<(RawEntry, PkgMember)>,
    undecoded: Vec<UndecodedName>,
    paths: PathBudget,
    xattrs: XattrBudget,
    /// The records of every payload so far, the ones that show nowhere too.
    seen: usize,
    piece: u64,
}

impl PayloadLists {
    /// Adds the payload at `folder` as a folder, and the files `records` lists in it. Reads to
    /// the payload's end, so damage anywhere in it shows now, ❌ not in a file copied out later.
    fn read(&mut self, mut records: Records<Unpacked>, folder: &Item, payload: usize) -> Result<(), ArchiveError> {
        self.entries.push((
            RawEntry {
                name: folder.path.clone(),
                is_dir: true,
                link: None,
                size: None,
                compressed_size: 0,
                modified: folder.modified,
                encrypted: false,
                mode: None,
                xattrs: Vec::new(),
                sidecar_xattrs: None,
            },
            PkgMember(Place::Nothing),
        ));
        let in_pieces = payload::is_in_pieces(&folder.path);
        let mut next = self.record(&mut records)?;
        while let Some(record) = next.take() {
            let content = match record.kind {
                Kind::Link => self.link(&mut records, &record)?,
                Kind::File => self.file(&mut records, &record)?,
                Kind::Folder | Kind::Other => Content::default(),
            };
            next = self.record(&mut records)?;

            // A big file goes on in the next record while its pieces are whole ones.
            let (mut size, mut last, mut pieces) = (record.size, record.size, None);
            while in_pieces && record.kind == Kind::File && last == self.piece {
                let Some(more) = next.take_if(|more| more.kind == Kind::File && more.name == record.name) else {
                    break;
                };
                pieces = Some(Pieces::of(&record, self.piece));
                last = more.size;
                size = size.saturating_add(last);
                next = self.record(&mut records)?;
            }
            let packed = Packed {
                payload,
                at: record.at,
                size,
                pieces,
            };
            self.add(&folder.path, record, content, packed)?;
        }
        Ok(records.finish()?)
    }

    fn record(&mut self, records: &mut Records<impl Read>) -> Result<Option<Record>, ArchiveError> {
        let record = records.next()?;
        self.seen += 1;
        if self.seen > MAX_TREE_NODES {
            return Err(ArchiveError::TooManyItems { max: MAX_TREE_NODES });
        }
        Ok(record)
    }

    fn link(&mut self, records: &mut Records<impl Read>, record: &Record) -> Result<Content, ArchiveError> {
        let target = if record.size > MAX_LINK_TARGET_BYTES as u64 {
            LinkTarget::Unreadable
        } else {
            LinkTarget::of_bytes(&records.content()?)
        };
        self.paths.take(target.held_bytes())?;
        Ok(Content {
            link: Some(target),
            sidecar: None,
        })
    }

    fn file(&mut self, records: &mut Records<impl Read>, record: &Record) -> Result<Content, ArchiveError> {
        let leaf = record.name.rsplit(|byte| *byte == b'/').next().unwrap_or_default();
        let sidecar = if leaf.starts_with(b"._") && record.size <= apple_double::MAX_SIDECAR_BYTES {
            Some(self.xattrs.keep(apple_double::parse(&records.content()?)))
        } else {
            None
        };
        Ok(Content { link: None, sidecar })
    }

    fn add(&mut self, folder: &str, record: Record, content: Content, packed: Packed) -> Result<(), ArchiveError> {
        let is_dir = record.kind == Kind::Folder;
        // The folder the payload itself is has an entry already.
        if record.kind == Kind::Other || (is_dir && matches!(&*record.name, b"." | b"./")) {
            return Ok(());
        }
        let name = record.name.strip_prefix(b"./").unwrap_or(&record.name);
        let mut path = Vec::with_capacity(folder.len() + 1 + name.len());
        path.extend_from_slice(folder.as_bytes());
        path.push(b'/');
        path.extend_from_slice(name);
        self.paths.take(path.len().min(MAX_ENTRY_PATH_BYTES + 1))?;
        let name = if path.len() > MAX_ENTRY_PATH_BYTES {
            // The sanitizer quarantines it by its length: hold enough to be too long.
            String::from_utf8_lossy(&path[..=MAX_ENTRY_PATH_BYTES]).into_owned()
        } else {
            String::from_utf8(path).unwrap_or_else(|err| {
                let stand_in = String::from_utf8_lossy(err.as_bytes()).into_owned();
                self.undecoded.push(UndecodedName {
                    entry: self.entries.len(),
                    bytes: err.into_bytes(),
                });
                stand_in
            })
        };
        let is_file = record.kind == Kind::File;
        let entry = RawEntry {
            name,
            is_dir,
            link: content.link,
            size: Some(if is_file { packed.size } else { 0 }),
            // It has none of its own: it's a range of the payload's one stream.
            compressed_size: 0,
            modified: Some(record.modified),
            encrypted: false,
            mode: Some(record.mode),
            xattrs: Vec::new(),
            sidecar_xattrs: content.sidecar,
        };
        let place = if is_file {
            Place::InPayload(packed)
        } else {
            Place::Nothing
        };
        self.entries.push((entry, PkgMember(place)));
        Ok(())
    }
}

/// What a record's content says about it, for the few the listing reads.
// DEFAULT-OK: a record whose content nobody read.
#[derive(Default)]
struct Content {
    link: Option<LinkTarget>,
    sidecar: Option<Vec<Xattr>>,
}

impl Payload {
    /// The unpacked payload from its start.
    fn open(&self, heap: u64, source: Arc<dyn ArchiveByteSource>) -> Result<Unpacked, ArchiveError> {
        let unpacked = self.wrapping.open(content(heap, &self.stored, source)?)?;
        Ok(BufReader::with_capacity(CHUNK_SIZE, unpacked))
    }

    /// The files in it, `None` when it holds something else.
    fn records(
        &self,
        heap: u64,
        source: Arc<dyn ArchiveByteSource>,
    ) -> Result<Option<Records<Unpacked>>, ArchiveError> {
        Ok(Records::open(self.open(heap, source)?)?)
    }
}

impl PkgStore {
    pub(super) fn new(contents: Contents, members: HashMap<Arc<str>, PkgMember>) -> Self {
        Self { contents, members }
    }

    /// Where the file at `inner` comes in a one-pass extract: first the files that sit in the
    /// package on their own, then payload after payload.
    pub(super) fn stream_position(&self, inner: &str) -> Option<(u64, u64)> {
        match &self.members.get(inner)?.0 {
            Place::OnItsOwn { order, .. } => Some((0, *order)),
            Place::InPayload(packed) => Some((packed.payload as u64 + 1, packed.at)),
            Place::Nothing => None,
        }
    }

    /// Opens a streaming reader over the file at `inner`.
    pub(super) fn open_read(
        &self,
        inner: &str,
        source: Arc<dyn ArchiveByteSource>,
        runtime: &Runtime,
    ) -> Result<ArchiveEntryReader, ArchiveError> {
        match self.members.get(inner).map(|member| &member.0) {
            Some(Place::OnItsOwn { stored, .. }) => {
                let content = content(self.contents.heap, stored, source)?;
                Ok(ArchiveEntryReader::spawn_with(runtime, Some(stored.size), move |tx| {
                    pump_read(content, &tx, None, ArchiveError::from);
                }))
            }
            Some(Place::InPayload(packed)) => {
                let (contents, packed) = (self.contents.clone(), *packed);
                Ok(ArchiveEntryReader::spawn_with(runtime, Some(packed.size), move |tx| {
                    let opened =
                        contents.payloads[packed.payload]
                            .open(contents.heap, source)
                            .and_then(|mut unpacked| {
                                let is_wanted = discard(unpacked.by_ref().take(packed.at), || tx.is_closed())?;
                                Ok(is_wanted.then_some(unpacked))
                            });
                    match opened {
                        Ok(Some(unpacked)) => {
                            let file = Slice::new(unpacked, packed.size, packed.pieces);
                            pump_read(file, &tx, None, ArchiveError::from);
                        }
                        // The consumer left on the way there.
                        Ok(None) => {}
                        Err(err) => tx.send_err(err),
                    }
                }))
            }
            Some(Place::Nothing) | None => Err(ArchiveError::NotFound(inner.to_string())),
        }
    }
}

/// The unpacked content of a file the xar archive holds.
fn content(
    heap: u64,
    stored: &Stored,
    source: Arc<dyn ArchiveByteSource>,
) -> Result<Box<dyn Read + Send>, ArchiveError> {
    let packed = SourceRangeReader::new(source, heap.saturating_add(stored.offset), stored.len);
    let unpacked: Box<dyn Read + Send> = match stored.packing {
        Packing::None => Box::new(packed),
        Packing::Zlib => {
            let faults = InputFaults::default();
            let decoder = ZlibDecoder::new(faults.tap(packed));
            Box::new(faults.guard(decoder))
        }
        Packing::Bzip2 => open_decoder(Compression::Bzip2, Box::new(packed))?,
        Packing::Xz => open_decoder(Compression::Xz, Box::new(packed))?,
        Packing::Unknown => {
            return Err(ArchiveError::Unsupported(
                "a file packed in a way xar archives don't use".to_string(),
            ));
        }
    };
    Ok(Box::new(Checked::new(unpacked, stored)))
}

#[cfg(test)]
mod payload_test;
#[cfg(test)]
mod test_packages;
#[cfg(test)]
mod xar_test;
