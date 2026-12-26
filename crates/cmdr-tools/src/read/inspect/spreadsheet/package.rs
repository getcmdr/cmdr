//! A workbook's package: its XML parts, streamed through the archive layer under one budget.

use std::cell::Cell;
use std::io::{self, BufRead, Read};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cmdr_archive::{ArchiveIndex, ArchiveVolume};
use cmdr_fs::app_path::{AppNameBuf, AppPathBuf, PathArithmetic};
use cmdr_fs::volume::{Volume, VolumeReadStream};
use quick_xml::XmlVersion;
use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::{BytesStart, Event};
use quick_xml::reader::Reader;

use super::{Caps, StoppedBy};
use crate::sensitive::Protected;

/// Deeper than any part of a workbook goes. The parser keeps every open element's name.
const MAX_DEPTH: usize = 64;

/// Why a read ended before the end of its part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Halt {
    Stopped(StoppedBy),
    /// ❗ Refuses the whole workbook.
    Protected(Protected),
}

impl From<Protected> for Halt {
    fn from(reason: Protected) -> Self {
        Self::Protected(reason)
    }
}

pub(super) const DAMAGED: Halt = Halt::Stopped(StoppedBy::Damage);

pub(super) struct Package<'a> {
    archive: &'a ArchiveVolume,
    index: Arc<ArchiveIndex>,
    cancel: &'a AtomicBool,
    pub(super) caps: Caps,
    /// Bytes still allowed out of the package, over every part.
    left: Cell<u64>,
}

impl<'a> Package<'a> {
    /// `None` when the archive layer can't read its directory.
    pub(super) fn open(archive: &'a ArchiveVolume, cancel: &'a AtomicBool, caps: Caps) -> Option<Self> {
        let index = tauri::async_runtime::block_on(archive.index()).ok()?;
        Some(Self {
            archive,
            index,
            cancel,
            caps,
            left: Cell::new(caps.unpacked),
        })
    }

    /// The part at `name` (`/`-separated, no leading slash), or `None` when the package has none.
    /// Only ever a name in the package's own index, ❌ never a path or an address.
    pub(super) fn part(&'a self, name: &str) -> Result<Option<Xml<'a>>, Halt> {
        if self.index.get(name).is_none_or(|node| node.is_dir) {
            return Ok(None);
        }
        let mut at: AppPathBuf = self.archive.root().to_owned();
        for step in name.split('/') {
            let step = AppNameBuf::from_native_bytes(step.as_bytes()).map_err(|_| DAMAGED)?;
            at = at.join(&step).map_err(|_| DAMAGED)?;
        }
        let stream = tauri::async_runtime::block_on(self.archive.open_read_stream(&at)).map_err(|_| DAMAGED)?;
        let bytes = PartBytes {
            stream,
            chunk: Vec::new(),
            at: 0,
            token: 0,
            package: self,
            stop: None,
        };
        Ok(Some(Xml {
            reader: Reader::from_reader(bytes),
            buf: Vec::new(),
            depth: 0,
        }))
    }
}

/// One part's unpacked bytes, charged to the package's budget as they arrive.
struct PartBytes<'a> {
    stream: Box<dyn VolumeReadStream>,
    chunk: Vec<u8>,
    at: usize,
    /// Bytes read since the last event, which is what the parser holds in memory.
    token: usize,
    package: &'a Package<'a>,
    /// Set beside the `io::Error` the parser wraps, so the reason survives typed.
    stop: Option<StoppedBy>,
}

impl PartBytes<'_> {
    fn stopped(&mut self, by: StoppedBy) -> io::Error {
        self.stop = Some(by);
        io::Error::other("the workbook read stopped")
    }
}

impl BufRead for PartBytes<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.token > self.package.caps.token {
            return Err(self.stopped(StoppedBy::Size));
        }
        while self.at >= self.chunk.len() {
            if self.package.cancel.load(Ordering::Relaxed) {
                return Err(self.stopped(StoppedBy::Time));
            }
            let chunk = match tauri::async_runtime::block_on(self.stream.next_chunk()) {
                None => return Ok(&[]),
                Some(Ok(chunk)) => chunk,
                Some(Err(_)) => return Err(self.stopped(StoppedBy::Damage)),
            };
            let Some(left) = self.package.left.get().checked_sub(chunk.len() as u64) else {
                return Err(self.stopped(StoppedBy::Size));
            };
            self.package.left.set(left);
            self.chunk = chunk;
            self.at = 0;
        }
        Ok(&self.chunk[self.at..])
    }

    fn consume(&mut self, amount: usize) {
        self.at += amount;
        self.token += amount;
    }
}

impl Read for PartBytes<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let ready = self.fill_buf()?;
        let taken = ready.len().min(buf.len());
        buf[..taken].copy_from_slice(&ready[..taken]);
        self.consume(taken);
        Ok(taken)
    }
}

/// One part's XML, event by event.
pub(super) struct Xml<'a> {
    reader: Reader<PartBytes<'a>>,
    buf: Vec<u8>,
    depth: usize,
}

impl Xml<'_> {
    /// The next event, or `None` at the end of a part whose every element closed.
    pub(super) fn next(&mut self) -> Result<Option<Event<'_>>, Halt> {
        self.buf.clear();
        self.reader.get_mut().token = 0;
        // Not `?` inside: a failed read holds the reader, whose bytes know why they stopped.
        let event = match self.reader.read_event_into(&mut self.buf) {
            Ok(event) => event,
            Err(_) => return Err(Halt::Stopped(self.reader.get_ref().stop.unwrap_or(StoppedBy::Damage))),
        };
        match &event {
            Event::Start(_) => {
                self.depth += 1;
                if self.depth > MAX_DEPTH {
                    return Err(DAMAGED);
                }
            }
            Event::End(_) => self.depth = self.depth.saturating_sub(1),
            // The file ended inside an element: rows may be missing.
            Event::Eof if self.depth > 0 => return Err(DAMAGED),
            Event::Eof => return Ok(None),
            _ => {}
        }
        Ok(Some(event))
    }
}

/// The attribute with this local name, entities resolved. `None` when absent or malformed.
pub(super) fn attribute(start: &BytesStart<'_>, name: &str) -> Option<String> {
    start
        .attributes()
        .with_checks(false)
        .map_while(Result::ok)
        .find(|attribute| attribute.key.local_name().as_ref() == name)
        .and_then(|attribute| attribute.normalized_value(XmlVersion::Implicit1_0).ok())
        .map(|value| value.into_owned())
}

/// Appends the character data `event` holds. ❌ An entity the file declares itself is never
/// expanded: only XML's own five and character references resolve, and any other says nothing.
pub(super) fn push_text(event: &Event<'_>, into: &mut String) {
    match event {
        Event::Text(text) => into.push_str(text),
        Event::CData(data) => into.push_str(data),
        Event::GeneralRef(reference) => match reference.resolve_char_ref() {
            Ok(Some(c)) => into.push(c),
            _ => into.push_str(resolve_predefined_entity(reference).unwrap_or_default()),
        },
        _ => {}
    }
}
