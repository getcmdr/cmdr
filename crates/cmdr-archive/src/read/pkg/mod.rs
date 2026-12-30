//! macOS installer packages (`.pkg`), read-only: a xar archive ([`xar`]) whose files each sit
//! in it on their own, so a read seeks to one. An old-style package is a folder already, and
//! never gets here.
//!
//! A package's signature isn't checked: what's shown is what's in it, whoever signed it.

mod xar;

use std::collections::HashMap;
use std::io::Read;
use std::sync::Arc;

use cmdr_fs::rt::Runtime;
use flate2::read::ZlibDecoder;

use super::damage::InputFaults;
use super::error::ArchiveError;
use super::format::{Compression, open_decoder};
use super::link_target::LinkTarget;
use super::raw::RawEntry;
use super::reader::{ArchiveEntryReader, pump_read};
use super::source::{ArchiveByteSource, SourceRangeReader};
use xar::{Checked, Item, ItemKind, Packing, Stored};

/// One file's read handle.
#[derive(Debug, Clone)]
pub(super) struct PkgMember(Option<Stored>);

/// The package's entry store: each file's read handle by its sanitized inner path.
pub(super) struct PkgStore {
    /// Where the offsets count from.
    heap: u64,
    members: HashMap<Arc<str>, PkgMember>,
}

/// Reads what the package at `source` holds, and where its heap starts.
pub(super) fn parse(source: &dyn ArchiveByteSource) -> Result<(Vec<(RawEntry, PkgMember)>, u64), ArchiveError> {
    let (items, heap) = xar::read_list(source)?;
    Ok((items.into_iter().filter_map(entry).collect(), heap))
}

fn entry(item: Item) -> Option<(RawEntry, PkgMember)> {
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
    Some((entry, PkgMember(stored)))
}

impl PkgStore {
    pub(super) fn new(heap: u64, members: HashMap<Arc<str>, PkgMember>) -> Self {
        Self { heap, members }
    }

    /// Opens a streaming reader over the file at `inner`.
    pub(super) fn open_read(
        &self,
        inner: &str,
        source: Arc<dyn ArchiveByteSource>,
        runtime: &Runtime,
    ) -> Result<ArchiveEntryReader, ArchiveError> {
        let stored = self
            .members
            .get(inner)
            .and_then(|member| member.0.as_ref())
            .ok_or_else(|| ArchiveError::NotFound(inner.to_string()))?;
        let content = content(self.heap, stored, source)?;
        Ok(ArchiveEntryReader::spawn_with(runtime, Some(stored.size), move |tx| {
            pump_read(content, &tx, None, ArchiveError::from);
        }))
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
mod test_packages;
#[cfg(test)]
mod xar_test;
