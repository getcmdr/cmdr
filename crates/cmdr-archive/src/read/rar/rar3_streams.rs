//! RAR 2.9–4.x compressed data made at run time, so a test can have a member of
//! any packed size without a big file in the repo: an LZ stream of literals, a PPMd
//! stream, and an archive that repeats a block of either as often as a test asks
//! without holding it in memory. Written from compcol's documentation of the
//! format and `ppmd-rust`'s RAR-flavored encoder (`Ppmd7a`).

use std::io::{self, Write};

use super::super::source::ArchiveByteSource;
use super::test_builder::{Builder4, File4, file4_header};

/// The escape byte a PPMd block starts with, which a literal stream leaves out.
const PPMD_ESCAPE: u8 = 2;
/// What the escape byte then says: a block header follows, or the data ends.
const NEW_TABLES: u8 = 0;
const END_OF_DATA: u8 = 2;

/// Bits, most significant first, as RAR 3 reads them.
#[derive(Default)]
struct Bits {
    out: Vec<u8>,
    used: usize,
}

impl Bits {
    fn put(&mut self, value: u32, count: usize) {
        for bit in (0..count).rev() {
            if self.used.is_multiple_of(8) {
                self.out.push(0);
            }
            let last = self.out.len() - 1;
            self.out[last] |= ((value >> bit & 1) as u8) << (7 - self.used % 8);
            self.used += 1;
        }
    }
}

/// The main code gives every byte nine bits (a set bit, then the byte) and these
/// symbols three.
const END_OF_BLOCK: u32 = 0b000;
const FILTER: u32 = 0b001;
const LONG_MATCH: u32 = 0b011;

/// An LZ block's header: the code lengths of its four codes.
fn lz_header(bits: &mut Bits) {
    bits.put(0b00, 2); // An LZ block, with code lengths of its own.
    for symbol in 0..20 {
        bits.put(if matches!(symbol, 0 | 1 | 3 | 9) { 2 } else { 0 }, 4);
    }
    let code = |length| match length {
        0 => 0b00,
        1 => 0b01,
        3 => 0b10,
        _ => 0b11,
    };
    let main = (0..299).map(|symbol| match symbol {
        0..=255 => 9,
        256..=258 | 298 => 3,
        _ => 0,
    });
    // The distance, low-distance, and length codes: two one-bit symbols each.
    let two_symbols = |size| (0..size).map(|symbol| u8::from(symbol < 2));
    for length in main
        .chain(two_symbols(60))
        .chain(two_symbols(17))
        .chain(two_symbols(28))
    {
        bits.put(code(length), 2);
    }
}

fn literals(bits: &mut Bits, data: &[u8]) {
    for &byte in data {
        bits.put(0x100 | u32::from(byte), 9);
    }
}

/// A run of 258 copies of the byte before it: 10 bits.
fn run_of_258(bits: &mut Bits) {
    bits.put(LONG_MATCH, 3);
    bits.put(31, 5); // Length 227 + 31.
    bits.put(0, 1); // Distance 1.
}

/// What ends a member: no more tables here, and the solid group's next member
/// brings its own.
fn end_of_member(bits: &mut Bits) {
    bits.put(END_OF_BLOCK, 3);
    bits.put(0b01, 2);
}

/// Packed data and what it unpacks to, as a start, a block repeated `times`, and
/// an end.
pub(super) struct Repeating {
    pub start: Vec<u8>,
    pub block: Vec<u8>,
    pub times: usize,
    pub end: Vec<u8>,
    /// What the start, each block, and the end unpack to.
    unpacked: [Vec<u8>; 3],
}

impl Repeating {
    /// `packed` as it is, said to unpack to `data`.
    pub(super) fn once(packed: Vec<u8>, data: &[u8]) -> Self {
        Self {
            start: packed,
            block: Vec::new(),
            times: 0,
            end: Vec::new(),
            unpacked: [data.to_vec(), Vec::new(), Vec::new()],
        }
    }

    pub(super) fn packed_len(&self) -> u64 {
        (self.start.len() + self.block.len() * self.times + self.end.len()) as u64
    }

    fn unpacked_len_and_crc(&self) -> (u32, u32) {
        let [start, block, end] = &self.unpacked;
        let mut crc = crc32fast::Hasher::new();
        crc.update(start);
        (0..self.times).for_each(|_| crc.update(block));
        crc.update(end);
        let len = start.len() + block.len() * self.times + end.len();
        (u32::try_from(len).expect("under 4 GiB unpacked"), crc.finalize())
    }
}

/// One LZ block of literals, at least `packed` bytes long: `data`, over and over.
/// `data` is a multiple of eight bytes, so a repeat starts on a whole byte.
pub(super) fn lz_literals(data: &[u8], packed: u64) -> Repeating {
    assert!(data.len().is_multiple_of(8), "eight literals are nine whole bytes");
    let mut start = Bits::default();
    lz_header(&mut start);
    let mut lead = Vec::new();
    while !start.used.is_multiple_of(8) {
        literals(&mut start, b"x");
        lead.push(b'x');
    }
    let mut block = Bits::default();
    literals(&mut block, data);
    let mut end = Bits::default();
    end_of_member(&mut end);
    Repeating {
        times: packed.div_ceil(block.out.len() as u64) as usize,
        start: start.out,
        block: block.out,
        end: end.out,
        unpacked: [lead, data.to_vec(), Vec::new()],
    }
}

/// `times` LZ blocks that unpack to nothing: each one only announces the next.
pub(super) fn lz_empty_blocks(times: usize) -> Repeating {
    let mut block = Bits::default();
    lz_header(&mut block);
    block.put(END_OF_BLOCK, 3);
    block.put(1, 1); // New tables follow, on the next whole byte.
    Repeating {
        start: Vec::new(),
        block: block.out,
        times,
        end: Vec::new(),
        unpacked: [Vec::new(), Vec::new(), Vec::new()],
    }
}

/// An LZ stream of `a`s: 10 bits for each 258 bytes it unpacks to.
/// Answers the packed bytes and how many `a`s they hold.
pub(super) fn lz_long_run(runs: usize) -> (Vec<u8>, usize) {
    let mut bits = Bits::default();
    lz_header(&mut bits);
    literals(&mut bits, b"a");
    (0..runs).for_each(|_| run_of_258(&mut bits));
    end_of_member(&mut bits);
    (bits.out, 1 + 258 * runs)
}

/// An LZ member of `data` with a filter over it whose program is none of the ones RAR
/// writes: two bytes, the second of them the program and the first its checksum.
pub(super) fn lz_unknown_filter(data: &[u8]) -> Vec<u8> {
    let mut bits = Bits::default();
    lz_header(&mut bits);
    bits.put(FILTER, 3);
    // It names a program and a length, and five bytes follow.
    bits.put(0b1010_0100, 8);
    for number in [0, 0, data.len() as u32, 2] {
        bits.put(0b00, 2); // A number of four bits.
        bits.put(number, 4);
    }
    bits.put(0x5555, 16);
    literals(&mut bits, data);
    end_of_member(&mut bits);
    bits.out
}

/// An LZ block of `data` that says a block with new tables follows it.
pub(super) fn lz_block_before_another(data: &[u8]) -> Vec<u8> {
    let mut bits = Bits::default();
    lz_header(&mut bits);
    literals(&mut bits, data);
    bits.put(END_OF_BLOCK, 3);
    bits.put(1, 1);
    bits.out
}

/// A PPMd block header that starts a model of `mebibytes` (1 to 256), order 2, the
/// fastest.
pub(super) fn ppmd_header(mebibytes: u32) -> [u8; 2] {
    let size = u8::try_from(mebibytes - 1).expect("1 to 256 MiB");
    [0b1010_0001, size]
}

/// One PPMd block of `data` (which leaves out byte 2) in a model of `mebibytes`,
/// ended by the control code `then`.
fn ppmd_block(data: &[u8], mebibytes: u32, then: u8) -> Vec<u8> {
    assert!(!data.contains(&PPMD_ESCAPE), "the escape byte would need escaping");
    let mut encoder =
        ppmd_rust::Ppmd7aEncoder::new(ppmd_header(mebibytes).to_vec(), 2, mebibytes << 20).expect("a valid model");
    encoder.write_all(data).expect("encode");
    encoder.write_all(&[PPMD_ESCAPE, then]).expect("encode");
    encoder.finish(false).expect("encode")
}

/// `times` PPMd blocks of nothing, each starting a new model of `mebibytes`: the most
/// work and memory traffic for the fewest bytes, eight a model.
pub(super) fn ppmd_models(mebibytes: u32, times: usize) -> Vec<u8> {
    ppmd_block(b"", mebibytes, NEW_TABLES).repeat(times)
}

/// `data` over and over in PPMd blocks, each starting a new model of `mebibytes`,
/// at least `packed` bytes long and at least two blocks.
pub(super) fn ppmd_blocks(data: &[u8], mebibytes: u32, packed: u64) -> Repeating {
    let block = ppmd_block(data, mebibytes, NEW_TABLES);
    Repeating {
        start: Vec::new(),
        times: packed.div_ceil(block.len() as u64) as usize,
        block,
        end: ppmd_block(data, mebibytes, END_OF_DATA),
        unpacked: [Vec::new(), data.to_vec(), data.to_vec()],
    }
}

/// A RAR 4 archive with a compressed member `m0`, `m1`, … for each of `members`,
/// in one solid group or each alone, read without ever being whole in memory.
pub(super) struct RepeatingRar {
    pieces: Vec<(u64, Vec<u8>)>,
    size: u64,
}

impl RepeatingRar {
    pub(super) fn new(members: &[Repeating], solid: bool) -> Self {
        let mut rar = Self {
            pieces: Vec::new(),
            size: 0,
        };
        rar.push(Builder4::new().build(), 1);
        for (at, member) in members.iter().enumerate() {
            let mut file = File4::stored("m", b"");
            let name = format!("m{at}");
            file.name = name.as_bytes();
            file.method = 0x33;
            file.flags = if solid && at > 0 { 0x10 } else { 0 };
            file.pack_size = Some(u32::try_from(member.packed_len()).expect("under 4 GiB packed"));
            file.unpacked = Some(member.unpacked_len_and_crc());
            rar.push(file4_header(&file), 1);
            rar.push(member.start.clone(), 1);
            rar.push(member.block.clone(), member.times);
            rar.push(member.end.clone(), 1);
        }
        rar
    }

    fn push(&mut self, piece: Vec<u8>, times: usize) {
        if piece.is_empty() || times == 0 {
            return;
        }
        self.size += (piece.len() * times) as u64;
        self.pieces.push((self.size, piece));
    }
}

impl ArchiveByteSource for RepeatingRar {
    fn size(&self) -> u64 {
        self.size
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let mut filled = 0;
        while filled < buf.len() {
            let at = offset + filled as u64;
            let index = self.pieces.partition_point(|(end, _)| *end <= at);
            let Some((end, piece)) = self.pieces.get(index) else {
                break;
            };
            // Every repeat ends where the piece's last one does, so counting back
            // from there finds the place in it.
            let left = end - at;
            let from = (piece.len() as u64 - 1 - (left - 1) % piece.len() as u64) as usize;
            let n = (piece.len() - from).min(buf.len() - filled);
            buf[filled..filled + n].copy_from_slice(&piece[from..from + n]);
            filled += n;
        }
        Ok(filled)
    }
}
