//! Sparse files in a tar: the map that says where the stored bytes go, and a
//! reader that puts the holes back. `DETAILS.md` § "Sparse files in a tar".
//!
//! `tar -S`, and bsdtar without being asked, leave a file's holes out and store
//! what's between them end to end. Read as it's stored, such a file is shorter
//! than it was, with every byte after the first hole in the wrong place. The map
//! comes in one of four spellings: GNU tar's own headers, and three in pax records
//! (`GNU.sparse.*`, versions 0.0, 0.1, and 1.0). A map that doesn't add up is a
//! file nobody can put together: ❌ never read by a guess.

use std::io::{self, Read};
use std::sync::Arc;

use super::error::ArchiveError;
use super::tar_input::field_number;
use super::tar_pax::{Malformed, PaxRecords, number};

/// The most stored pieces the sparse files of one archive may have in all, 16
/// bytes each, since the index holds them as long as it lives. Past it the archive
/// is `TooLarge`. 4,000,000 is a 1 TB disk image with a hole every 250 KB.
const MAX_SEGMENTS: usize = 4_000_000;

/// The unit a map kept with the data is padded to.
const BLOCK: usize = 512;

/// A stretch of a sparse file that's stored.
#[derive(Debug, PartialEq, Eq)]
struct Segment {
    /// Where it goes in the file.
    at: u64,
    len: u64,
}

/// Where a sparse file's stored bytes go.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct SparseMap {
    /// In order, none empty, none overlapping another.
    segments: Vec<Segment>,
    /// The file's size, holes included.
    size: u64,
    /// How much of the stored data comes before the file's: a map kept there.
    preamble: u64,
}

impl SparseMap {
    /// The map `pairs` (offset and length) spell, for a file of `size` bytes with
    /// `stored` ones in the archive, `preamble` of them the map's own. `None` when
    /// the numbers don't add up.
    fn new(pairs: &[(u64, u64)], size: u64, preamble: u64, stored: u64) -> Option<Self> {
        let mut segments = Vec::with_capacity(pairs.len());
        let (mut end, mut data) = (0u64, 0u64);
        for &(at, len) in pairs {
            // Data after a piece that ends inside a block has no agreed place.
            if at < end || (len > 0 && !data.is_multiple_of(BLOCK as u64)) {
                return None;
            }
            end = at.checked_add(len)?;
            data = data.checked_add(len)?;
            if len > 0 {
                segments.push(Segment { at, len });
            }
        }
        // Every writer ends the map where the file ends, with an empty piece if it
        // has to, so a map cut short shows.
        let adds_up = end == size && i64::try_from(size).is_ok() && preamble.checked_add(data)? == stored;
        segments.shrink_to_fit();
        adds_up.then_some(Self {
            segments,
            size,
            preamble,
        })
    }

    /// The file's size, holes included.
    pub(super) fn size(&self) -> u64 {
        self.size
    }

    /// What the archive holds of it, the map included if it's kept there.
    pub(super) fn stored(&self) -> u64 {
        self.preamble + self.segments.iter().map(|segment| segment.len).sum::<u64>()
    }
}

/// A sparse file's map as its headers spell it, before anyone checked it.
pub(super) struct SparseHeaders {
    pieces: Pieces,
    /// The file's size, holes included, when it can be read.
    size: Option<u64>,
}

/// Where the pieces of a map are.
enum Pieces {
    /// In the headers, `None` when some number can't be read. `preamble` bytes at
    /// the start of the data are headers too (GNU tar's own spelling).
    Listed {
        pairs: Option<Vec<(u64, u64)>>,
        preamble: u64,
    },
    /// At the start of the data (pax records, version 1.0).
    WithData,
}

impl SparseHeaders {
    /// A sparse file whose map nobody can read.
    pub(super) fn unreadable() -> Self {
        Self {
            pieces: Pieces::Listed {
                pairs: None,
                preamble: 0,
            },
            size: None,
        }
    }

    /// How much of the data the headers make up.
    pub(super) fn preamble(&self) -> u64 {
        match self.pieces {
            Pieces::Listed { preamble, .. } => preamble,
            Pieces::WithData => 0,
        }
    }

    /// The sparse file `records` describe, if they do, for a member of `stored`
    /// bytes in the archive.
    pub(super) fn in_pax(records: &PaxRecords, stored: u64) -> Option<Self> {
        let is_sparse =
            |record: Result<(&[u8], &[u8]), Malformed>| record.is_ok_and(|(key, _)| key.starts_with(b"GNU.sparse."));
        if !records.iter().any(is_sparse) {
            // Solaris's and star's spellings, which `tar` and bsdtar don't read either:
            // known, so what's stored never passes for the file.
            let is_solaris = records.get("SUN.holesdata").is_some();
            let is_star = records
                .get("SCHILY.realsize")
                .is_some_and(|size| number(size) != Some(stored));
            return (is_solaris || is_star).then(Self::unreadable);
        }
        let size = records
            .get("GNU.sparse.realsize")
            .or_else(|| records.get("GNU.sparse.size"))
            .and_then(number);
        let version = (records.get("GNU.sparse.major"), records.get("GNU.sparse.minor"));
        let pieces = match version {
            (Some(b"1"), Some(b"0")) => Pieces::WithData,
            (None | Some(b"0"), _) => Pieces::Listed {
                pairs: pax_pairs(records),
                preamble: 0,
            },
            _ => return Some(Self::unreadable()),
        };
        Some(Self { pieces, size })
    }

    /// The map, read off the front of `data` where it's kept there, for a member
    /// with `stored` bytes in the archive. `Ok(None)` when it doesn't add up.
    pub(super) fn read_map(
        self,
        stored: u64,
        data: &mut impl Read,
        budget: &mut SegmentBudget,
    ) -> Result<Option<SparseMap>, ArchiveError> {
        let (pairs, preamble) = match self.pieces {
            Pieces::Listed { pairs, preamble } => (pairs, preamble),
            Pieces::WithData => pairs_with_data(data, budget)?,
        };
        let (Some(pairs), Some(size)) = (pairs, self.size) else {
            return Ok(None);
        };
        budget.check(pairs.len())?;
        let map = SparseMap::new(&pairs, size, preamble, stored);
        if let Some(map) = &map {
            budget.take(map.segments.len())?;
        }
        Ok(map)
    }
}

/// How many more [`MAX_SEGMENTS`] leaves one archive.
pub(super) struct SegmentBudget(usize);

impl SegmentBudget {
    pub(super) fn for_archive() -> Self {
        Self(MAX_SEGMENTS)
    }

    fn take(&mut self, segments: usize) -> Result<(), ArchiveError> {
        self.check(segments)?;
        self.0 -= segments;
        Ok(())
    }

    fn check(&self, segments: usize) -> Result<(), ArchiveError> {
        if segments > self.0 {
            return Err(ArchiveError::TooLarge(format!(
                "its sparse files exceed the {MAX_SEGMENTS}-piece limit"
            )));
        }
        Ok(())
    }
}

/// GNU tar's own spelling of a map, gathered from its headers.
pub(super) struct GnuMap {
    pairs: Option<Vec<(u64, u64)>>,
    size: Option<u64>,
}

impl GnuMap {
    pub(super) fn new(header: &tar::GnuHeader) -> Self {
        let mut map = Self {
            pairs: Some(Vec::new()),
            size: field(&header.realsize, header.real_size()),
        };
        map.add(&header.sparse);
        map
    }

    /// Adds what the slots of one header hold. An empty one says nothing.
    pub(super) fn add(&mut self, slots: &[tar::GnuSparseHeader]) {
        for slot in slots.iter().filter(|slot| !slot.is_empty()) {
            let at = field(&slot.offset, slot.offset());
            let len = field(&slot.numbytes, slot.length());
            match (&mut self.pairs, at.zip(len)) {
                (Some(pairs), Some(pair)) => pairs.push(pair),
                _ => self.pairs = None,
            }
        }
    }

    /// The map, `preamble` bytes of whose headers count as data.
    pub(super) fn finish(self, preamble: u64) -> SparseHeaders {
        SparseHeaders {
            pieces: Pieces::Listed {
                pairs: self.pairs,
                preamble,
            },
            size: self.size,
        }
    }
}

fn field(field: &[u8; 12], number: io::Result<u64>) -> Option<u64> {
    field_number(field, number.ok()?)
}

/// Versions 0.0 (a record for each number, in order) and 0.1 (one with them all).
fn pax_pairs(records: &PaxRecords) -> Option<Vec<(u64, u64)>> {
    let mut pairs = Vec::new();
    if let Some(map) = records.get("GNU.sparse.map") {
        let mut numbers = map.split(|byte| *byte == b',').map(number);
        while let Some(at) = numbers.next() {
            pairs.push((at?, numbers.next()??));
            if pairs.len() > MAX_SEGMENTS {
                // Too many for `read_map`, whatever comes after.
                return Some(pairs);
            }
        }
    } else {
        let mut offset = None;
        for (key, value) in records.iter().map_while(Result::ok) {
            match key {
                b"GNU.sparse.offset" if offset.is_none() => offset = Some(number(value)?),
                b"GNU.sparse.numbytes" => pairs.push((offset.take()?, number(value)?)),
                b"GNU.sparse.offset" => return None,
                _ => {}
            }
        }
        if offset.is_some() {
            return None;
        }
    }
    let claimed = records.get("GNU.sparse.numblocks").map(number);
    let adds_up = claimed.is_none_or(|claimed| claimed == u64::try_from(pairs.len()).ok());
    adds_up.then_some(pairs)
}

/// Version 1.0: how many pieces, then each one's offset and length, a line for
/// each number, padded to a block. With how much of `data` that took.
#[allow(clippy::type_complexity, reason = "the pairs, if they can be read, and a length")]
fn pairs_with_data(
    data: &mut impl Read,
    budget: &SegmentBudget,
) -> Result<(Option<Vec<(u64, u64)>>, u64), ArchiveError> {
    let mut lines = Lines {
        data,
        block: [0; BLOCK],
        at: BLOCK,
        read: 0,
    };
    let Some(count) = lines.number()?.and_then(|count| usize::try_from(count).ok()) else {
        return Ok((None, lines.read));
    };
    budget.check(count)?;
    let mut pairs = Vec::new();
    for _ in 0..count {
        let (Some(at), Some(len)) = (lines.number()?, lines.number()?) else {
            return Ok((None, lines.read));
        };
        pairs.push((at, len));
    }
    Ok((Some(pairs), lines.read))
}

/// The numbers a map kept with the data holds, one a line, read a block at a time.
struct Lines<R> {
    data: R,
    block: [u8; BLOCK],
    at: usize,
    read: u64,
}

impl<R: Read> Lines<R> {
    /// The next line's number, or `None` when it's none, or the data ends first.
    fn number(&mut self) -> Result<Option<u64>, ArchiveError> {
        let mut digits = Vec::new();
        // One more than the longest number has.
        while digits.len() <= 20 {
            if self.at == BLOCK {
                match self.data.read_exact(&mut self.block) {
                    Ok(()) => {}
                    Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
                    Err(err) => return Err(err.into()),
                }
                self.at = 0;
                self.read += BLOCK as u64;
            }
            let byte = self.block[self.at];
            self.at += 1;
            if byte == b'\n' {
                return Ok(number(&digits));
            }
            digits.push(byte);
        }
        Ok(None)
    }
}

/// `stored`, a member's data as the archive holds it, as the file it's of: with
/// its holes back when it's a sparse one's.
pub(super) fn unpacked<'a>(stored: impl Read + 'a, map: Option<Arc<SparseMap>>) -> Box<dyn Read + 'a> {
    match map {
        None => Box::new(stored),
        Some(map) => Box::new(Unpacked {
            stored,
            preamble: map.preamble,
            map,
            segment: 0,
            at: 0,
        }),
    }
}

/// A sparse file's contents. Stored bytes that end early are an error, ❌ never a
/// hole.
struct Unpacked<R> {
    stored: R,
    map: Arc<SparseMap>,
    /// What's left to pass over in front of the file's own bytes.
    preamble: u64,
    /// The first segment that isn't behind us.
    segment: usize,
    at: u64,
}

impl<R: Read> Read for Unpacked<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.preamble > 0 {
            let passed = io::copy(&mut self.stored.by_ref().take(self.preamble), &mut io::sink())?;
            if passed < self.preamble {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            self.preamble = 0;
        }
        let (is_stored, end) = match self.map.segments.get(self.segment) {
            Some(segment) if self.at < segment.at => (false, segment.at),
            Some(segment) => (true, segment.at + segment.len),
            None => (false, self.map.size),
        };
        let within = buf.len().min(usize::try_from(end - self.at).unwrap_or(usize::MAX));
        let buf = &mut buf[..within];
        let read = if is_stored {
            self.stored.read(buf)?
        } else {
            buf.fill(0);
            within
        };
        if is_stored && read == 0 && within > 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.at += read as u64;
        if is_stored && self.at == end {
            self.segment += 1;
        }
        Ok(read)
    }
}

#[cfg(test)]
#[path = "tar_sparse_test.rs"]
mod tar_sparse_test;
