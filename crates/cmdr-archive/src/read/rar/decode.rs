//! Unpacking RAR's compressed data: the ONE file that imports `compcol`. It picks
//! the decoder an entry's header asks for, sizes and caps what that decoder may
//! allocate before constructing it, drives it over the entry's packed bytes in
//! bounded chunks, and maps its errors to `ArchiveError`. No compcol type leaves
//! this file.
//!
//! compcol is young and breaks in minors, and its `Error` is `#[non_exhaustive]`,
//! so the compiler can't flag a variant a bump adds: [`map_error`] names every
//! variant of 0.8.3 and sends the rest to `Corrupt`. Re-read `compcol::Error`, and
//! the decoders' constructors and memory notes, on every compcol bump.
//!
//! - RAR 5 (compression version 0, or version 1's dictionary over version 0's
//!   algorithm): `compcol::rar5`. Streams; its window is ours to size.
//! - RAR 2.9–4.x (`UNP_VER` 29 and 36): `compcol::rar3`, LZ plus PPMd plus the
//!   standard VM filters. Streams, fixed 4 MiB dictionary; its PPMd model is sized
//!   by a byte in the stream, up to [`RAR3_PPMD_MEMORY_LIMIT`].
//! - RAR 2.x (`UNP_VER` 20 and 26): `compcol::rar2`. Streams, fixed 1 MiB window.
//! - Refused by name, `Unsupported`: RAR 7's large-dictionary algorithm (version 1)
//!   and RAR 1.5 data (`UNP_VER` 15; compcol's `rar1` isn't license-clean).

use compcol::{Decoder as _, Status};

use super::super::error::ArchiveError;
use super::super::format::{RAR3_PPMD_MEMORY_LIMIT, RAR5_WINDOW_LIMIT};
use super::super::reader::CHUNK_SIZE;
use super::entry::Method;
use super::vint::corrupt;

/// How many packed bytes one feed hands a decoder.
const FEED_SIZE: usize = 64 * 1024;
/// compcol's smallest RAR 5 window, and RAR 5's smallest dictionary (N = 0).
const MIN_WINDOW: u64 = 128 << 10;
/// A RAR 5 window never shrinks below `min(dictionary, this)`: compcol refuses a
/// filter whose block is longer than half the window, and filter blocks reach 4
/// MiB, so a smaller window would turn a real executable's x86 filter `Corrupt`.
const WINDOW_FLOOR: u64 = 8 << 20;
/// Compression-information bit 0x100000 (the technote's "bit 21"): version-1
/// dictionary bits over the version-0 algorithm.
const V1_DICTIONARY_V0_ALGORITHM: u64 = 0x10_0000;
/// Calls in a row that move nothing before a decoder counts as stuck. compcol's
/// decoders always progress or fail, so this is a backstop against a loop.
const MAX_IDLE_CALLS: u32 = 64;
/// How many packed bytes one call hands compcol's `rar3`, so a call stays short and
/// a closed reader stops soon, whatever the blocks in them cost to decode. The worst
/// they can hold is 32 PPMd blocks that each start a new model.
const RAR3_PIECE: usize = 256;
/// How many zeros follow a RAR 3 member's packed bytes, in pieces like them. compcol
/// decodes a member's last 16 KiB (`PPMD_SYMBOL_MARGIN`) only once it has as much
/// behind them, else all in ONE `finish` call: two thousand new PPMd models, over a
/// minute nobody could stop. A sound member never reads them, and one that ends too
/// early fails its checksum on them, which every RAR 4 file has.
const RAR3_TRAILER: usize = 17 * 1024;
/// A RAR 3 block header's first byte: a PPMd block (the top bit) that starts a new
/// model, whose size in MiB (minus one) is the next byte.
const PPMD_NEW_MODEL: u8 = 0xa0;

/// The decoder an entry's data needs, validated (and its window sized) before
/// anything allocates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Codec {
    /// RAR 5, with the window to allocate (a power of two within the cap).
    Rar5 { window: usize },
    /// RAR 2.9–4.x.
    Rar3,
    /// RAR 2.x.
    Rar2,
}

/// The codec for a RUN of members one decoder unpacks in turn: a solid group's
/// members from its start, unpacking to `total` bytes together. A lone entry is a run
/// of one; `None` for its stored data.
/// Every refusal is typed and happens here, before a read.
///
/// A RAR 5 window serves the whole run, so it's sized for the LARGEST dictionary
/// any member declares and the run's total (libarchive never shrinks a solid
/// window either: `rar5_solid_window_grow` and `_shrink` pin both directions).
/// Every member is checked, since each header names its own algorithm.
pub(super) fn codec_for_run(members: &[Method], total: u64) -> Result<Option<Codec>, ArchiveError> {
    let Some(&first) = members.first() else {
        return Err(corrupt("a decode of no members"));
    };
    if members.len() > 1 && members.contains(&Method::Stored) {
        // Whether a stored member's bytes join the solid dictionary is nowhere
        // documented, and no RAR writer we know makes one.
        return Err(unsupported("a stored member in a RAR solid group"));
    }
    match first {
        Method::Stored => Ok(None),
        Method::Rar5(_) => {
            let mut dictionary = 0;
            for &method in members {
                let Method::Rar5(info) = method else {
                    return Err(unsupported("a RAR solid group mixing methods"));
                };
                if (info >> 7) & 0x7 > 5 {
                    return Err(unsupported("an unknown RAR 5 compression method"));
                }
                dictionary = dictionary.max(rar5_dictionary(info)?);
            }
            Ok(Some(Codec::Rar5 {
                window: rar5_window(dictionary, total)?,
            }))
        }
        Method::Rar4 { .. } => {
            let mut codec = None;
            for &method in members {
                let Method::Rar4 { unp_ver } = method else {
                    return Err(unsupported("a RAR solid group mixing methods"));
                };
                let this = rar4_codec(unp_ver)?;
                if codec.is_some_and(|codec| codec != this) {
                    return Err(unsupported("a RAR solid group mixing algorithms"));
                }
                codec = Some(this);
            }
            // compcol's `rar2` has no solid mode.
            if codec == Some(Codec::Rar2) && members.len() > 1 {
                return Err(unsupported("a RAR 2 solid group"));
            }
            Ok(codec)
        }
    }
}

/// The decoder RAR 4's `UNP_VER` asks for, or a refusal by name.
fn rar4_codec(unp_ver: u8) -> Result<Codec, ArchiveError> {
    match unp_ver {
        15 => Err(unsupported("RAR 1.5")),
        20 | 26 => Ok(Codec::Rar2),
        29 | 36 => Ok(Codec::Rar3),
        _ => Err(unsupported("an unknown RAR 4 unpack version")),
    }
}

/// The dictionary a RAR 5 compression-information vint declares, in bytes.
///
/// From the technote (which counts bits from 1): the low six bits are the
/// algorithm version; mask 0x7c00 is N, a dictionary of `128 KiB << N`; with
/// version 1 only, mask 0xf8000 adds N's fraction in 32nds, and 0x100000 says the
/// data is really version 0's algorithm. Version 0 allows N up to 15 (4 GiB).
fn rar5_dictionary(info: u64) -> Result<u64, ArchiveError> {
    let n = (info >> 10) & 0x1f;
    let base = MIN_WINDOW << n;
    match info & 0x3f {
        0 if n <= 15 => Ok(base),
        0 => Err(corrupt("a version-0 dictionary over 4 GiB")),
        // Rounded up to a power of two, the only windows a decoder keeps.
        1 if info & V1_DICTIONARY_V0_ALGORITHM != 0 => {
            let fraction = (info >> 15) & 0x1f;
            Ok((base + base / 32 * fraction).next_power_of_two())
        }
        1 => Err(unsupported("RAR 7 large dictionary")),
        _ => Err(unsupported("an unknown RAR 5 compression version")),
    }
}

/// The window for `dictionary` over data unpacking to `group_total` bytes:
/// shrunk toward the data (no distance reaches past what was unpacked) but never
/// below `min(dictionary, WINDOW_FLOOR)`, and refused `TooLarge` over the cap.
fn rar5_window(dictionary: u64, group_total: u64) -> Result<usize, ArchiveError> {
    let fit = group_total
        .checked_next_power_of_two()
        .unwrap_or(u64::MAX)
        .min(dictionary);
    let window = dictionary.min(WINDOW_FLOOR).max(fit).max(MIN_WINDOW);
    if window > RAR5_WINDOW_LIMIT {
        return Err(ArchiveError::TooLarge(format!(
            "a RAR 5 dictionary over {} MiB on data that big",
            RAR5_WINDOW_LIMIT >> 20
        )));
    }
    usize::try_from(window).map_err(|_| ArchiveError::TooLarge("a RAR 5 window this machine can't hold".into()))
}

/// Member `k`'s packed bytes, read front to back: fills up to `buf.len()` and
/// answers `0` only once member `k`'s data is used up.
pub(super) type PackedReader<'a> = &'a mut dyn FnMut(usize, &mut [u8]) -> Result<usize, ArchiveError>;

/// One decoder over a RUN of members (a solid group's from its start, or a lone
/// entry), which owns compcol's state and unpacks the members in turn
/// ([`Self::next_member`]).
///
/// - RAR 5 decodes the run as ONE stream: the members' packed data back to back,
///   the unpack size their sum, and each member's start registered with
///   `add_file_boundary` (the x86 filters are relative to the file, so without
///   it only a filtered member corrupts).
/// - RAR 3 decodes member by member through `with_solid` + `begin_solid_member`:
///   each member's compressed data is its own byte stream over the shared
///   history, and `set_output_limit` covers the run as a whole.
/// - RAR 2 has no solid mode, so its runs are single entries ([`codec_for_run`]).
pub(super) struct Unpacker<'a> {
    inner: Inner,
    /// How many packed bytes one feed hands the decoder.
    feed_size: usize,
    /// Each member's unpacked size, in run order.
    sizes: Vec<u64>,
    /// The member the next [`Self::next_member`] call unpacks.
    next: usize,
    read: PackedReader<'a>,
    /// Whether the consumer left, asked before every decoder call: a stream can take
    /// packed bytes without end and unpack to nothing, so no failed `emit` would tell.
    gone: &'a dyn Fn() -> bool,
    /// The member whose packed bytes the feed comes from.
    packed_member: usize,
    /// The packed input ran out: the whole run's (RAR 5) or this member's.
    packed_ended: bool,
    /// The last feed and how far into it the decoder took it, which a RAR 5
    /// stream carries over into the next member.
    feed: Vec<u8>,
    start: usize,
    end: usize,
    /// The first bytes of the current RAR 3 member's packed data, up to two.
    opening: Vec<u8>,
    /// How much of the current RAR 3 member's [`RAR3_TRAILER`] is still to come.
    trailer: usize,
    /// Which members' packed data is padded past their compressed stream (AES
    /// works in whole blocks), and where the current one's stream ends.
    padded: Vec<bool>,
    frame: BlockFrame,
    /// For a lone entry of UNKNOWN size: the most bytes it may unpack to
    /// (`format::rar_unknown_size_limit`). Its stream runs to the last-block
    /// flag instead of to a size.
    ceiling: Option<u64>,
}

/// Where a RAR 5 member's compressed stream ends inside its packed data. An
/// encrypted member is padded to a whole AES block, and a solid run is decoded
/// as ONE stream, so the padding would land between two members' blocks. RAR 5
/// blocks carry their own sizes (a flags byte, a check byte, a one- to
/// four-byte little-endian size, then that many bytes), so the stream ends after
/// the block flagged last, and the rest isn't the decoder's.
#[derive(Default)]
struct BlockFrame {
    /// The bytes of the block header being read.
    header: Vec<u8>,
    /// Bytes of the current block's body still to come.
    body_left: u64,
    last: bool,
    done: bool,
}

/// RAR 5 block flags: the size field's length (minus one) and "last block".
const BLOCK_SIZE_BYTES: u8 = 0x18;
const BLOCK_LAST: u8 = 0x40;

impl BlockFrame {
    /// How many of `bytes`, the member's next packed bytes, belong to its
    /// compressed stream (always a prefix).
    fn take(&mut self, bytes: &[u8]) -> usize {
        let mut used = 0;
        while used < bytes.len() && !self.done {
            if self.body_left > 0 {
                let n = self.body_left.min((bytes.len() - used) as u64);
                used += n as usize;
                self.body_left -= n;
                self.done = self.body_left == 0 && self.last;
                continue;
            }
            self.header.push(bytes[used]);
            used += 1;
            let flags = self.header[0];
            let size_len = usize::from((flags & BLOCK_SIZE_BYTES) >> 3) + 1;
            if self.header.len() == 2 + size_len {
                self.body_left = self.header[2..]
                    .iter()
                    .rev()
                    .fold(0u64, |size, byte| (size << 8) | u64::from(*byte));
                self.last = flags & BLOCK_LAST != 0;
                self.done = self.body_left == 0 && self.last;
                self.header.clear();
            }
        }
        used
    }
}

enum Inner {
    Rar5(Box<compcol::rar5::Decoder>),
    Rar3(Box<compcol::rar3::Decoder>),
    Rar2(Box<compcol::rar2::Decoder>),
}

/// What one decoder call did.
struct Step {
    consumed: usize,
    written: usize,
    ended: bool,
}

impl<'a> Unpacker<'a> {
    /// A decoder for `codec` over a run of members that unpack to `sizes`, whose
    /// packed bytes `read` yields (decrypted). `padded` says, per member, whether
    /// its packed data runs past its compressed stream (encrypted data, padded to
    /// a whole AES block). A RAR 5 decoder allocates its (validated) window here.
    pub(super) fn new(
        codec: Codec,
        sizes: Vec<u64>,
        padded: &[bool],
        read: PackedReader<'a>,
    ) -> Result<Self, ArchiveError> {
        let total = sizes
            .iter()
            .try_fold(0u64, |total, size| total.checked_add(*size))
            .ok_or_else(|| corrupt("a solid group whose sizes overflow"))?;
        let inner = match codec {
            // Its constructor's size is rar5's only output bound: its
            // `set_output_limit` is the trait's no-op.
            Codec::Rar5 { window } => {
                let mut decoder = compcol::rar5::Decoder::with_unpack_size_and_window(total, window);
                let mut at = 0u64;
                for size in &sizes {
                    decoder.add_file_boundary(at);
                    at += size;
                }
                Inner::Rar5(Box::new(decoder))
            }
            Codec::Rar3 => {
                let first = sizes.first().copied().unwrap_or(0);
                let mut decoder =
                    compcol::rar3::Decoder::with_unpack_size(first).with_max_ppmd_memory(RAR3_PPMD_MEMORY_LIMIT);
                if sizes.len() > 1 {
                    decoder = decoder.with_solid();
                }
                decoder.set_output_limit(total);
                Inner::Rar3(Box::new(decoder))
            }
            Codec::Rar2 if sizes.len() > 1 => return Err(unsupported("a RAR 2 solid group")),
            Codec::Rar2 => Inner::Rar2(Box::new(compcol::rar2::Decoder::with_unpack_size(total))),
        };
        Ok(Self {
            inner,
            feed_size: FEED_SIZE,
            sizes,
            next: 0,
            read,
            gone: &|| false,
            packed_member: 0,
            packed_ended: false,
            feed: Vec::new(),
            start: 0,
            end: 0,
            opening: Vec::new(),
            trailer: RAR3_TRAILER,
            padded: padded.to_vec(),
            frame: BlockFrame::default(),
            ceiling: None,
        })
    }

    /// A decoder over ONE entry whose header says its unpacked size is unknown
    /// (RAR 5 file flag 0x8): it unpacks to the stream's last-block flag, and
    /// past `ceiling` bytes it refuses `TooLarge`, since nothing else bounds what
    /// a hostile stream unpacks to. Only RAR 5 writes such entries; RAR 2 and 3
    /// decoders need a size, so they refuse `Unsupported`. A lone entry only:
    /// with no size there'd be no telling where a next member starts, and
    /// compcol's `rar5` without one stops at the FIRST last-block flag.
    pub(super) fn of_unknown_size(
        codec: Codec,
        ceiling: u64,
        padded: bool,
        read: PackedReader<'a>,
    ) -> Result<Self, ArchiveError> {
        if !matches!(codec, Codec::Rar5 { .. }) {
            return Err(unsupported("a RAR 4 entry of unknown size"));
        }
        let mut unpacker = Self::new(codec, vec![u64::MAX], &[padded], read)?;
        unpacker.ceiling = Some(ceiling);
        Ok(unpacker)
    }

    /// The same decoder, stopping before its next call once `gone` says the
    /// consumer left.
    pub(super) fn stopping_once(mut self, gone: &'a dyn Fn() -> bool) -> Self {
        self.gone = gone;
        self
    }

    /// The same decoder fed `feed_size` bytes at a time, so a test can watch the
    /// feeding discipline over a small archive.
    #[cfg(test)]
    pub(super) fn with_feed_size(mut self, feed_size: usize) -> Self {
        self.feed_size = feed_size;
        self
    }

    fn decoder(&mut self) -> &mut dyn compcol::Decoder {
        match &mut self.inner {
            Inner::Rar5(decoder) => decoder.as_mut(),
            Inner::Rar3(decoder) => decoder.as_mut(),
            Inner::Rar2(decoder) => decoder.as_mut(),
        }
    }

    /// One `decode` call, or `finish` once the packed input has run out.
    fn step(&mut self, input: Option<&[u8]>, output: &mut [u8]) -> Result<(Step, Status), ArchiveError> {
        let decoder = self.decoder();
        let (progress, status) = match input {
            Some(input) => decoder.decode(input, output),
            None => decoder.finish(output),
        }
        .map_err(|err| self.refusal(err))?;
        let step = Step {
            consumed: progress.consumed,
            written: progress.written,
            ended: status == Status::StreamEnd,
        };
        Ok((step, status))
    }

    /// `err`, naming a PPMd model over the limit. compcol answers `Unsupported` both
    /// for that and for a feature it lacks, so the block header at the member's start
    /// tells them apart. One further in can't be found from out here and stays
    /// `Unsupported`; no RAR writer asks for such a model, so only a crafted archive
    /// gets there.
    fn refusal(&self, err: compcol::Error) -> ArchiveError {
        if matches!((&self.inner, err), (Inner::Rar3(_), compcol::Error::Unsupported))
            && let [flags, mebibytes] = self.opening[..]
            && flags & PPMD_NEW_MODEL == PPMD_NEW_MODEL
            && (usize::from(mebibytes) + 1) << 20 > RAR3_PPMD_MEMORY_LIMIT
        {
            return ArchiveError::TooLarge(format!("a RAR 4 PPMd model over {} MiB", RAR3_PPMD_MEMORY_LIMIT >> 20));
        }
        map_error(err)
    }

    /// Unpacks the run's next member, handing its bytes to `emit` in ≤
    /// [`CHUNK_SIZE`] chunks. `Ok(false)` when the consumer is gone.
    /// A stream that ends short of the member's size is `Corrupt`; the decoders
    /// never go past it.
    ///
    /// Feeding discipline: rar5 queues ALL input it's given and decodes a block
    /// only once the whole block (≤ 16 MiB) is queued, so a new feed goes in only
    /// after a call that wrote nothing with the last one taken. That bounds the
    /// queue at one block plus one feed, whatever the member's packed size.
    pub(super) fn next_member(
        &mut self,
        emit: &mut dyn FnMut(Vec<u8>) -> Result<bool, ArchiveError>,
    ) -> Result<bool, ArchiveError> {
        let member = self.next;
        let size = *self
            .sizes
            .get(member)
            .ok_or_else(|| corrupt("a member past the end of its run"))?;
        self.next += 1;
        if member > 0 {
            self.begin_member(member, size)?;
        }
        let mut feed = std::mem::take(&mut self.feed);
        feed.resize(self.feed_size, 0);
        let result = self.pump(&mut feed, size, emit);
        self.feed = feed;
        result
    }

    /// Moves a RAR 3 decoder on to `member`, which unpacks to `size` and reads
    /// its own packed bytes. A RAR 5 stream just carries on.
    fn begin_member(&mut self, member: usize, size: u64) -> Result<(), ArchiveError> {
        if !matches!(self.inner, Inner::Rar3(_)) {
            return Ok(());
        }
        // `begin_solid_member` wants the last member drained to its end, which
        // can take a call or two more (its end-of-member marker).
        let mut idle = 0;
        while !self.step(None, &mut [])?.0.ended {
            idle += 1;
            if idle > MAX_IDLE_CALLS {
                return Err(corrupt("a solid member that never ended"));
            }
        }
        if let Inner::Rar3(decoder) = &mut self.inner {
            decoder.begin_solid_member(size).map_err(map_error)?;
        }
        self.packed_member = member;
        self.packed_ended = false;
        (self.start, self.end) = (0, 0);
        self.opening.clear();
        self.trailer = RAR3_TRAILER;
        Ok(())
    }

    /// The next feed of packed bytes, crossing into the next member's data where
    /// the run is one stream (RAR 5), and leaving out a padded member's padding
    /// there; a RAR 3 member's are followed by its [`RAR3_TRAILER`]. `0` once the
    /// input ran out.
    fn refill(&mut self, feed: &mut [u8]) -> Result<usize, ArchiveError> {
        let one_stream = matches!(self.inner, Inner::Rar5(_));
        loop {
            let n = (self.read)(self.packed_member, feed)?;
            if n > 0 {
                if !(one_stream && self.padded.get(self.packed_member) == Some(&true)) {
                    return Ok(n);
                }
                // Past the member's last block: padding, read on to its end.
                match self.frame.take(&feed[..n]) {
                    0 => continue,
                    kept => return Ok(kept),
                }
            }
            if matches!(self.inner, Inner::Rar3(_)) {
                let zeros = self.trailer.min(feed.len());
                feed[..zeros].fill(0);
                self.trailer -= zeros;
                return Ok(zeros);
            }
            if !one_stream || self.packed_member + 1 >= self.sizes.len() {
                return Ok(0);
            }
            self.packed_member += 1;
            self.frame = BlockFrame::default();
        }
    }

    fn pump(
        &mut self,
        feed: &mut [u8],
        size: u64,
        emit: &mut dyn FnMut(Vec<u8>) -> Result<bool, ArchiveError>,
    ) -> Result<bool, ArchiveError> {
        let mut produced = 0u64;
        let mut out = chunk_for(size);
        let mut filled = 0;
        let mut idle = 0;
        let piece = match self.inner {
            Inner::Rar3(_) => RAR3_PIECE,
            Inner::Rar5(_) | Inner::Rar2(_) => usize::MAX,
        };
        while produced < size {
            if (self.gone)() {
                return Ok(false);
            }
            let piece_end = self.end.min(self.start.saturating_add(piece));
            let input = (!self.packed_ended || self.start < self.end).then(|| &feed[self.start..piece_end]);
            let (step, status) = self.step(input, &mut out[filled..])?;
            self.start += step.consumed;
            filled += step.written;
            produced += step.written as u64;
            if let Some(ceiling) = self.ceiling
                && produced > ceiling
            {
                return Err(ArchiveError::TooLarge(format!(
                    "a RAR entry of unknown size unpacking past {} MiB",
                    ceiling >> 20
                )));
            }
            if filled == out.len() {
                let next = chunk_for(size - produced);
                if !emit(std::mem::replace(&mut out, next))? {
                    return Ok(false);
                }
                filled = 0;
            }
            if step.written > 0 || step.consumed > 0 {
                idle = 0;
                continue;
            }
            if step.ended {
                break;
            }
            if status == Status::InputEmpty && self.start == self.end && !self.packed_ended {
                self.start = 0;
                self.end = self.refill(feed)?;
                let missing = 2 - self.opening.len();
                self.opening.extend(feed[..self.end].iter().take(missing));
                self.packed_ended = self.end == 0;
                continue;
            }
            idle += 1;
            if idle > MAX_IDLE_CALLS {
                return Err(corrupt("compressed data the decoder stopped making progress on"));
            }
        }
        if self.ceiling.is_some() {
            // An unsized stream ends at its last block, mid-chunk.
            out.truncate(filled);
            return if out.is_empty() { Ok(true) } else { emit(out) };
        }
        if produced < size {
            return Err(corrupt("compressed data that ends before its unpacked size"));
        }
        Ok(true)
    }
}

/// The next output chunk's buffer: a full chunk, or what's left of the member.
fn chunk_for(remaining: u64) -> Vec<u8> {
    vec![0u8; remaining.min(CHUNK_SIZE as u64) as usize]
}

fn unsupported(what: &str) -> ArchiveError {
    ArchiveError::Unsupported(what.to_string())
}

/// compcol's error as ours. Every 0.8.3 variant is named, so a bump that adds one
/// lands in the `_` arm (`Corrupt`) until someone reads it.
fn map_error(err: compcol::Error) -> ArchiveError {
    use compcol::Error as E;
    match err {
        // A filter or program this decoder lacks (RAR 5's ARM filter, a custom
        // RAR 3 VM program), or a PPMd model over the limit or that it couldn't allocate.
        E::Unsupported => unsupported("RAR data this decoder can't unpack"),
        E::OutputLimitExceeded => corrupt("compressed data unpacking past its declared size"),
        E::Corrupt
        | E::UnexpectedEnd
        | E::OutputTooSmall
        | E::BadHeader
        | E::InvalidBlockType
        | E::InvalidHuffmanTree
        | E::InvalidDistance
        | E::ChecksumMismatch
        | E::TrailerMismatch
        | E::NeedDictionary => corrupt(&format!("compressed data the decoder refused ({err})")),
        _ => corrupt(&format!("compressed data the decoder refused ({err})")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1 << 20;

    /// A version-0 compression-information vint: method 3, dictionary `128 KiB << n`.
    fn v0(n: u64) -> u64 {
        (3 << 7) | (n << 10)
    }

    #[test]
    fn the_dictionary_reads_the_way_the_technote_lays_it_out() {
        assert_eq!(rar5_dictionary(v0(0)).unwrap(), 128 << 10);
        assert_eq!(rar5_dictionary(v0(6)).unwrap(), 8 * MIB);
        assert_eq!(rar5_dictionary(v0(15)).unwrap(), 4096 * MIB);
        assert!(matches!(rar5_dictionary(v0(16)), Err(ArchiveError::Corrupt(_))));
        // Version 1 over version 0's algorithm: 1 GiB plus 3/32, rounded up.
        let v1 = 1 | V1_DICTIONARY_V0_ALGORITHM | (13 << 10) | (3 << 15);
        assert_eq!(rar5_dictionary(v1).unwrap(), 2048 * MIB);
        assert!(matches!(
            rar5_dictionary(1 | (13 << 10)),
            Err(ArchiveError::Unsupported(_))
        ));
        assert!(matches!(rar5_dictionary(2), Err(ArchiveError::Unsupported(_))));
    }

    #[test]
    fn the_window_shrinks_toward_the_data_but_not_below_the_filter_floor() {
        // A 10 MB file in a 1 GiB dictionary: 16 MiB.
        assert_eq!(rar5_window(1024 * MIB, 10_000_000).unwrap() as u64, 16 * MIB);
        // Tiny data keeps the floor, so a 4 MiB filter block still fits.
        assert_eq!(rar5_window(1024 * MIB, 100).unwrap() as u64, 8 * MIB);
        // A dictionary under the floor is the window.
        assert_eq!(rar5_window(256 << 10, 100).unwrap() as u64, 256 << 10);
        assert_eq!(rar5_window(128 << 10, 0).unwrap() as u64, 128 << 10);
        // Huge data in a huge dictionary: refused before anything allocates.
        assert!(matches!(
            rar5_window(2048 * MIB, 3 << 30),
            Err(ArchiveError::TooLarge(_))
        ));
        // A 2 GiB dictionary over small data opens.
        assert_eq!(rar5_window(2048 * MIB, 50_000).unwrap() as u64, 8 * MIB);
        assert_eq!(rar5_window(2048 * MIB, u64::MAX).ok(), None);
    }

    #[test]
    fn rar4_versions_pick_their_decoder_or_refuse_by_name() {
        let rar4 = |unp_ver| codec_for_run(&[Method::Rar4 { unp_ver }], 100);
        assert_eq!(rar4(29).unwrap(), Some(Codec::Rar3));
        assert_eq!(rar4(36).unwrap(), Some(Codec::Rar3));
        assert_eq!(rar4(20).unwrap(), Some(Codec::Rar2));
        assert_eq!(rar4(26).unwrap(), Some(Codec::Rar2));
        assert!(matches!(rar4(15), Err(ArchiveError::Unsupported(_))));
        assert!(matches!(rar4(99), Err(ArchiveError::Unsupported(_))));
        assert_eq!(codec_for_run(&[Method::Stored], 5).unwrap(), None);
        assert!(matches!(
            codec_for_run(&[Method::Rar5(6 << 7)], 5),
            Err(ArchiveError::Unsupported(_))
        ));
    }

    #[test]
    fn every_compcol_error_maps_typed() {
        use compcol::Error as E;
        assert!(matches!(map_error(E::Unsupported), ArchiveError::Unsupported(_)));
        for err in [E::Corrupt, E::UnexpectedEnd, E::InvalidDistance, E::OutputLimitExceeded] {
            assert!(matches!(map_error(err), ArchiveError::Corrupt(_)), "{err:?}");
        }
    }
}
