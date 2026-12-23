//! What the `tar` parser reads: the decoded stream, held to a limit on each
//! member's metadata, and with a hard link's size set right where a tar claims
//! one for data it doesn't hold.

use std::collections::VecDeque;
use std::io::{self, Read};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::damage::{InputFaults, Tapped};
use super::error::ArchiveError;
use super::format::{TarCodec, open_tar_decoder};
use super::source::{ArchiveByteSource, SourceReader};

/// The most a tar may put between one member's data and the next's: the headers,
/// long-name, long-link, and pax records of one member, which the `tar` crate
/// reads whole before it hands the member over. Past it the read stops there and
/// the archive is `TooLarge`.
///
/// 48 MiB fits the largest xattr we carry (`apple_double::MAX_SIDECAR_BYTES`, 16
/// MiB) as bsdtar writes it, raw and again in base64 (38 MiB). Names need a
/// thousandth of that.
const MAX_MEMBER_METADATA_BYTES: u64 = 48 * 1024 * 1024;

/// A tar's unit: every header is one, and data is padded to it.
const BLOCK: usize = 512;

/// Where a header says what kind of entry it is.
const KIND_AT: usize = 156;

/// What the `tar` parser may still read of its input. Each member handed over
/// grants its data plus [`MAX_MEMBER_METADATA_BYTES`] for whatever describes the
/// next one, so metadata is what the limit catches, however long the data is.
#[derive(Clone)]
struct Allowance(Arc<AtomicU64>);

impl Allowance {
    fn grant(&self, data: u64) {
        self.0
            .store(data.saturating_add(MAX_MEMBER_METADATA_BYTES), Ordering::Relaxed);
    }

    fn left(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }

    /// How much of what's left is the last member's data: none, and the parser is
    /// at the headers in front of the next one.
    fn data_left(&self) -> u64 {
        self.left().saturating_sub(MAX_MEMBER_METADATA_BYTES)
    }

    fn take(&self, read: usize) {
        self.0.store(self.left().saturating_sub(read as u64), Ordering::Relaxed);
    }
}

/// The `tar` parser's input: the decoded stream, tapped, read within its
/// [`Allowance`].
pub(super) struct TarInput {
    decoded: Tapped<Box<dyn Read + Send>>,
    allowance: Allowance,
    /// Read off `decoded` and not handed out yet: a header, and the blocks that
    /// were looked at to judge it.
    ahead: VecDeque<u8>,
    /// Whether a pax record went by, so a hard link's size is its data's.
    is_pax: bool,
}

impl Read for TarInput {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.allowance.left();
        if left == 0 && !buf.is_empty() {
            // `OutOfMemory` is what `ArchiveError` types as `TooLarge`.
            return Err(io::Error::new(
                io::ErrorKind::OutOfMemory,
                format!("a tar member's metadata exceeds the {MAX_MEMBER_METADATA_BYTES}-byte limit"),
            ));
        }
        let data = self.allowance.data_left();
        let at_block = left.min(MAX_MEMBER_METADATA_BYTES).is_multiple_of(BLOCK as u64);
        if data == 0 && at_block && !buf.is_empty() {
            self.look_at_header()?;
        }
        // Up to the data's end, or the block's: what's after either is a header
        // to look at first.
        let to_block_end = match left % BLOCK as u64 {
            0 => BLOCK as u64,
            rest => rest,
        };
        let limit = if data == 0 { to_block_end } else { data };
        let within = buf.len().min(usize::try_from(limit).unwrap_or(usize::MAX));
        let read = if self.ahead.is_empty() {
            self.decoded.read(&mut buf[..within])?
        } else {
            self.ahead.read(&mut buf[..within])?
        };
        self.allowance.take(read);
        Ok(read)
    }
}

impl TarInput {
    /// Looks at the header block the parser reads next, and sets a hard link's
    /// size to 0 when the archive holds no data for it: POSIX had writers put the
    /// file's size there in 1988 and no data after it, and lets pax tars store
    /// data since 2001. The parser takes the size at its word, so it would read
    /// the members after the link as its data.
    ///
    /// So the size stands once the archive showed a pax record, and otherwise
    /// only when what follows is neither a header nor the archive's end, which is
    /// how bsdtar tells them apart too.
    fn look_at_header(&mut self) -> io::Result<()> {
        self.fill(1)?;
        // The kinds it matters for, before a checksum is summed for every member.
        if !matches!(self.ahead.get(KIND_AT), Some(b'1' | b'x' | b'g')) {
            return Ok(());
        }
        let Some(mut header) = self.header_at(0) else {
            return Ok(());
        };
        let kind = header.entry_type();
        self.is_pax |= kind.is_pax_local_extensions() || kind.is_pax_global_extensions();
        if self.is_pax || !kind.is_hard_link() || header.entry_size().unwrap_or(0) == 0 {
            return Ok(());
        }
        self.fill(3)?;
        let ends_here = self.ahead.iter().skip(BLOCK).all(|byte| *byte == 0);
        if ends_here || self.header_at(1).is_some() {
            header.set_size(0);
            header.set_cksum();
            for (slot, byte) in self.ahead.iter_mut().zip(header.as_bytes()) {
                *slot = *byte;
            }
        }
        Ok(())
    }

    /// Reads on until `blocks` blocks are ahead, or the stream ends.
    fn fill(&mut self, blocks: usize) -> io::Result<()> {
        let mut block = [0u8; BLOCK];
        while self.ahead.len() < blocks * BLOCK {
            let want = (blocks * BLOCK - self.ahead.len()).min(BLOCK);
            match self.decoded.read(&mut block[..want]) {
                Ok(0) => break,
                Ok(read) => self.ahead.extend(&block[..read]),
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                Err(err) => return Err(err),
            }
        }
        Ok(())
    }

    /// The block `index` blocks ahead, when it's a header whose checksum holds,
    /// summed as unsigned bytes or, like some old writers did, as signed ones.
    fn header_at(&self, index: usize) -> Option<tar::Header> {
        let bytes: Vec<u8> = self.ahead.iter().skip(index * BLOCK).take(BLOCK).copied().collect();
        if bytes.len() < BLOCK {
            return None;
        }
        let header = tar::Header::from_byte_slice(&bytes).clone();
        let claimed = i64::from(header.cksum().ok()?);
        let summed = |of: fn(u8) -> i64| {
            let checksum_field = 148..156;
            let sum: i64 = bytes
                .iter()
                .enumerate()
                .filter(|(at, _)| !checksum_field.contains(at))
                .map(|(_, byte)| of(*byte))
                .sum();
            sum + 8 * i64::from(b' ')
        };
        let holds = claimed == summed(i64::from) || claimed == summed(|byte| i64::from(byte.cast_signed()));
        holds.then_some(header)
    }
}

/// The parser's side of its input: the faults it met, and its allowance.
pub(super) struct InputState {
    pub(super) faults: InputFaults,
    allowance: Allowance,
}

impl InputState {
    /// The next member, its error classified and its data granted. ❗ Every walk
    /// goes through here: a member taken straight off `entries` grants nothing,
    /// so the walk would stop inside its data.
    pub(super) fn next_member<'a>(
        &self,
        entries: &mut tar::Entries<'a, TarInput>,
    ) -> Option<Result<tar::Entry<'a, TarInput>, ArchiveError>> {
        let mut entry = match entries.next()? {
            Ok(entry) => entry,
            Err(err) => return Some(Err(self.faults.classify(err).into())),
        };
        self.allowance.grant(stored_len(&mut entry));
        Some(Ok(entry))
    }
}

/// The bytes `entry`'s data takes in the stream, padding included. A GNU sparse
/// member's `size` is its unpacked one, holes and all, so its stored size comes
/// from where the `tar` crate takes it: the pax `size` record, else the header.
fn stored_len(entry: &mut tar::Entry<'_, TarInput>) -> u64 {
    let size = if entry.header().entry_type().is_gnu_sparse() {
        pax_size(entry).unwrap_or_else(|| entry.header().entry_size().unwrap_or(0))
    } else {
        entry.size()
    };
    size.checked_next_multiple_of(BLOCK as u64).unwrap_or(u64::MAX)
}

/// The first pax `size` record's value, when it has a valid one.
fn pax_size(entry: &mut tar::Entry<'_, TarInput>) -> Option<u64> {
    let records = entry.pax_extensions().ok()??;
    let record = records
        .map_while(Result::ok)
        .find(|record| record.key() == Ok("size"))?;
    record.value().ok()?.parse().ok()
}

/// The `tar` parser over `source`'s decoded stream, and its input's state: a
/// header or skip failure (`tar` says "unexpected EOF during skip" as `Other`)
/// on bytes that arrived fine is damage, so the parser's errors pass
/// [`InputFaults::classify`] (`super::damage`), and [`InputState::next_member`]
/// keeps each member's metadata within the [`Allowance`]. Entry reads need no
/// classifying: they only pass the input's own errors up.
pub(super) fn open_archive(
    source: Arc<dyn ArchiveByteSource>,
    codec: TarCodec,
) -> Result<(tar::Archive<TarInput>, InputState), ArchiveError> {
    let decoded = open_tar_decoder(codec, Box::new(SourceReader::new(source)))?;
    let faults = InputFaults::default();
    let allowance = Allowance(Arc::new(AtomicU64::new(MAX_MEMBER_METADATA_BYTES)));
    let input = TarInput {
        decoded: faults.tap(decoded),
        allowance: allowance.clone(),
        ahead: VecDeque::new(),
        is_pax: false,
    };
    Ok((tar::Archive::new(input), InputState { faults, allowance }))
}
