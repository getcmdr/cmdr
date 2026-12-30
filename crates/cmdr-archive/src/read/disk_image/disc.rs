//! Discs (`.iso`): ISO 9660, with the long names of Joliet or Rock Ridge, and UDF.
//!
//! The library reads both, and gets these wrong or leaves them out, so they're seen to here
//! (each compared with macOS's own mount, macOS 27.0.1, 2026-12-30):
//!
//! - It prefers Rock Ridge to Joliet even where Rock Ridge records no names, as on every disc
//!   `hdiutil` makes, and then shows `A RATHER LONG FILE NAME T.TEXT`. [`Disc`] hides the mark
//!   that announces Rock Ridge, so it takes Joliet as macOS does.
//! - It ends a folder early, without a word, where the file does. To it, [`Disc`] is longer than
//!   any folder reaches, and a read past what's there is damage.
//! - It hands out the raw bytes of a file the disc packs or scatters in a way it doesn't know
//!   ([`Oddity::Unreadable`]), and lists a Mac file's resource fork as a second file of the
//!   same name ([`Oddity::NotAnItem`]).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use atlas_fs_core::error::Result;
use atlas_fs_core::fs::{FileSystem, NodeId, Stream};
use atlas_fs_core::io::block::{BlockSource, check_range};
use atlas_iso9660 as iso9660;
use atlas_udf as udf;

use super::super::error::ArchiveError;
use super::super::link_target::LinkTarget;
use super::bytes::ImageBytes;
use super::{ImageVolume, VolumeKind, damaged, facts};

/// Where a disc starts to say what it is, and how long each thing it says there is.
const DESCRIPTORS_AT: u64 = 32 * 1024;
const DESCRIPTOR: usize = 2048;

/// The most descriptors looked at. Real discs have up to about eight.
const MAX_DESCRIPTORS: u64 = 64;

/// The most bytes listing one disc may read. The records of 2,000,000 items, which is what a
/// tree may hold, take about half. Without it, a small disc whose folders all claim the same
/// long run of zeros would be read for days.
const MAX_LISTING_BYTES: u64 = 16 * 1024 * 1024 * 1024;

/// How long an ISO 9660 disc is to the library: past every place a record can name.
const ENDLESS: u64 = 1 << 50;

/// The most continuations of one record's extra fields that are followed.
const MAX_CONTINUATIONS: usize = 8;

/// The longest target a link may have as its content, as macOS's own limit for a path.
const MAX_LINK_BYTES: u64 = 1024;

/// Which file system a disc has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Standard {
    Iso9660,
    /// Beside an ISO 9660 one too, which then often holds a note about it and nothing else
    /// (Windows installers).
    Udf,
}

/// What an ISO 9660 record says that the library passes over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Oddity {
    None,
    /// Another file's resource fork.
    NotAnItem,
    /// A file whose stored bytes aren't its content one after another.
    Unreadable,
}

/// Which file system `disk` has if it's a disc.
pub(super) fn standard_of(
    bytes: &ImageBytes,
    disk: &dyn BlockSource,
) -> std::result::Result<Option<Standard>, ArchiveError> {
    let mut found = None;
    for number in 0..MAX_DESCRIPTORS {
        let mut head = [0; 6];
        let at = DESCRIPTORS_AT + number * DESCRIPTOR as u64;
        if at + head.len() as u64 > disk.len() {
            break;
        }
        bytes.call(|| disk.read_at(at, &mut head))?;
        match &head[1..] {
            b"CD001" => found = Some(Standard::Iso9660),
            b"NSR02" | b"NSR03" => return Ok(Some(Standard::Udf)),
            b"BEA01" | b"BOOT2" | b"CDW02" | b"TEA01" => {}
            _ => break,
        }
    }
    Ok(found)
}

/// Mounts the disc in `disk`.
pub(super) fn mount(
    bytes: &Arc<ImageBytes>,
    disk: Arc<dyn BlockSource>,
    standard: Standard,
) -> std::result::Result<ImageVolume, ArchiveError> {
    let mut disc = Disc {
        bytes: Arc::clone(bytes),
        len: disk.len(),
        disk,
        block: DESCRIPTOR as u64,
        hidden: None,
        listing_bytes_left: AtomicU64::new(MAX_LISTING_BYTES),
        standard,
    };
    let (disc, files): (_, Arc<dyn FileSystem>) = match standard {
        Standard::Udf => {
            let disc = Arc::new(disc);
            let source: Arc<dyn BlockSource> = Arc::clone(&disc) as _;
            let files = bytes.call(|| udf::mount(source))?;
            (disc, Arc::new(files))
        }
        Standard::Iso9660 => {
            bytes.call(|| disc.read_descriptors())?;
            let disc = Arc::new(disc);
            let source: Arc<dyn BlockSource> = Arc::clone(&disc) as _;
            let files = bytes.call(|| iso9660::mount(source))?;
            (disc, Arc::new(files))
        }
    };
    let name = bytes.call(|| Ok(files.info().name))?;
    Ok(ImageVolume {
        name: facts::volume_name(&name),
        kind: VolumeKind::Disc,
        files,
        disc: Some(disc),
    })
}

/// The target of the link `node`, which the library names none for: `hdiutil` stores it as the
/// link's content.
pub(super) fn link_in_content(
    bytes: &ImageBytes,
    files: &dyn FileSystem,
    node: NodeId,
) -> std::result::Result<LinkTarget, ArchiveError> {
    let content = bytes.call(|| files.open(node, Stream::Data))?;
    if !(1..=MAX_LINK_BYTES).contains(&content.len()) {
        return Ok(LinkTarget::Unreadable);
    }
    let mut target = vec![0; usize::try_from(content.len()).unwrap_or(0)];
    bytes.call(|| content.read_at(0, &mut target))?;
    Ok(LinkTarget::of_bytes(&target))
}

/// A disc as the library reads it.
pub(super) struct Disc {
    bytes: Arc<ImageBytes>,
    disk: Arc<dyn BlockSource>,
    /// How long the library takes it to be.
    len: u64,
    /// The size of a logical block.
    block: u64,
    /// A byte the library is to read as zero.
    hidden: Option<u64>,
    listing_bytes_left: AtomicU64,
    standard: Standard,
}

impl Disc {
    /// Ends the count of what the listing reads: from here on it's the files' content.
    pub(super) fn is_listed(&self) {
        self.listing_bytes_left.store(u64::MAX, Ordering::Relaxed);
    }

    #[cfg(test)]
    pub(super) fn leave_for_listing(&self, bytes: u64) {
        self.listing_bytes_left.store(bytes, Ordering::Relaxed);
    }

    /// Reads whether an ISO 9660 disc's Joliet names are the better ones.
    fn read_descriptors(&mut self) -> Result<()> {
        let mut primary = None;
        let mut has_joliet = false;
        for number in 0..MAX_DESCRIPTORS {
            let at = DESCRIPTORS_AT + number * DESCRIPTOR as u64;
            if at + DESCRIPTOR as u64 > self.disk.len() {
                break;
            }
            let mut descriptor = [0; DESCRIPTOR];
            self.disk.read_at(at, &mut descriptor)?;
            if &descriptor[1..6] != b"CD001" {
                break;
            }
            match descriptor[0] {
                1 if primary.is_none() => primary = Some(descriptor),
                2 => has_joliet |= matches!(&descriptor[88..91], b"%/@" | b"%/C" | b"%/E"),
                255 => break,
                _ => {}
            }
        }
        // Without one, the library says what's wrong.
        let Some(primary) = primary else { return Ok(()) };
        let block = u64::from(u16::from_le_bytes([primary[128], primary[129]]));
        if !(512..=65536).contains(&block) || !block.is_power_of_two() {
            return Ok(());
        }
        self.block = block;
        self.len = ENDLESS;
        if has_joliet {
            self.hidden = self.useless_rock_ridge(&primary[156..190])?;
        }
        Ok(())
    }

    /// Where the root folder of the `root` record announces Rock Ridge, if none of the records
    /// it starts with has a Rock Ridge name.
    fn useless_rock_ridge(&self, root: &[u8]) -> Result<Option<u64>> {
        let start = (u64::from(long(root, 2)) + u64::from(root[1])) * self.block;
        let len = u64::from(long(root, 10)).min(self.block);
        if start + len > self.disk.len() {
            return Ok(None);
        }
        let mut folder = vec![0; usize::try_from(len).unwrap_or(0)];
        self.disk.read_at(start, &mut folder)?;
        let mut mark = None;
        let mut at = 0;
        while let Some(record) = record_at(&folder, at) {
            if at == 0 {
                mark = extra_fields(extra_area(record))
                    .find(|(_, field)| field.starts_with(b"SP"))
                    .map(|(offset, _)| start + (record.len() - extra_area(record).len() + offset) as u64);
            } else if !is_dot(record) && self.has_extra_field(record, |field| field.starts_with(b"NM"))? {
                return Ok(None);
            }
            at += record.len();
        }
        Ok(mark)
    }

    /// What the record at `node` says that the library passes over.
    pub(super) fn oddity(&self, node: NodeId) -> Result<Oddity> {
        const ASSOCIATED: u8 = 4;
        const FOLDER: u8 = 2;
        if self.standard != Standard::Iso9660 {
            return Ok(Oddity::None);
        }
        let mut len = [0; 1];
        self.read_at(node.0, &mut len)?;
        let mut record = vec![0; usize::from(len[0])];
        self.read_at(node.0, &mut record)?;
        let Some(record) = record_at(&record, 0) else {
            return Ok(Oddity::None);
        };
        if record[25] & FOLDER != 0 {
            return Ok(Oddity::None);
        }
        if record[25] & ASSOCIATED != 0 {
            return Ok(Oddity::NotAnItem);
        }
        // In pieces with gaps between them, squeezed by `mkzftree`, or with holes left out.
        let in_pieces = record[26] != 0 || record[27] != 0;
        let is_packed = |field: &[u8]| {
            (field.starts_with(b"ZF") && field.len() == 16)
                || (field.starts_with(b"SF") && matches!(field.len(), 12 | 21))
        };
        if in_pieces || self.has_extra_field(record, is_packed)? {
            return Ok(Oddity::Unreadable);
        }
        Ok(Oddity::None)
    }

    /// Whether `is_it` holds for an extra field of `record`, wherever it goes on.
    fn has_extra_field(&self, record: &[u8], is_it: impl Fn(&[u8]) -> bool) -> Result<bool> {
        let mut area = extra_area(record).to_vec();
        for _ in 0..=MAX_CONTINUATIONS {
            let mut next = None;
            for (_, field) in extra_fields(&area) {
                if is_it(field) {
                    return Ok(true);
                }
                if field.starts_with(b"CE") && field.len() >= 28 {
                    next = Some((long(field, 4), long(field, 12), long(field, 20)));
                }
            }
            let Some((block, offset, len)) = next else { break };
            if u64::from(offset) + u64::from(len) > self.block {
                break;
            }
            area = vec![0; usize::try_from(len).unwrap_or(0)];
            self.read_at(u64::from(block) * self.block + u64::from(offset), &mut area)?;
        }
        Ok(false)
    }
}

impl BlockSource for Disc {
    fn len(&self) -> u64 {
        self.len
    }

    fn sector_size(&self) -> u32 {
        DESCRIPTOR as u32
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<()> {
        self.bytes.still_wanted()?;
        check_range(offset, buf.len(), self.len)?;
        let len = buf.len() as u64;
        if offset + len > self.disk.len() {
            return Err(self.bytes.refuse(damaged("something past the disc's end")));
        }
        let left = self.listing_bytes_left.load(Ordering::Relaxed);
        if left != u64::MAX {
            let Some(left) = left.checked_sub(len) else {
                let refusal = ArchiveError::TooLarge("folders that take too much reading".to_string());
                return Err(self.bytes.refuse(refusal));
            };
            self.listing_bytes_left.store(left, Ordering::Relaxed);
        }
        self.disk.read_at(offset, buf)?;
        if let Some(at) = self.hidden.and_then(|hidden| hidden.checked_sub(offset))
            && let Some(byte) = usize::try_from(at).ok().and_then(|at| buf.get_mut(at))
        {
            *byte = 0;
        }
        Ok(())
    }
}

/// The directory record at `at` in `folder`, if a whole one is there.
fn record_at(folder: &[u8], at: usize) -> Option<&[u8]> {
    const SHORTEST: usize = 34;
    let len = usize::from(*folder.get(at)?);
    let record = folder.get(at..at + len)?;
    (len >= SHORTEST).then_some(record)
}

/// Whether `record` is the folder itself or the one around it.
fn is_dot(record: &[u8]) -> bool {
    record[32] == 1 && record[33] <= 1
}

/// What follows the name in `record`.
fn extra_area(record: &[u8]) -> &[u8] {
    let name = usize::from(record[32]);
    record
        .get(33 + name + usize::from(name.is_multiple_of(2))..)
        .unwrap_or_default()
}

/// The fields in `area`, each with where it is.
fn extra_fields(area: &[u8]) -> impl Iterator<Item = (usize, &[u8])> {
    let mut at = 0;
    std::iter::from_fn(move || {
        let len = usize::from(*area.get(at + 2)?);
        let field = area.get(at..at + len).filter(|_| len >= 4)?;
        let found = (at, field);
        at += len;
        Some(found)
    })
}

/// The little-endian number at `at`, which the caller knows to be there.
fn long(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}
