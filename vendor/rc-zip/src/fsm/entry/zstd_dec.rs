//! Zip method 93 (zstd), decoded by the pure-Rust `ruzstd` (Cmdr patch: see
//! `CMDR-PATCH.md`; upstream decodes through the C `zstd` crate).
//!
//! `ruzstd`'s `FrameDecoder` reads a frame header or a whole block from a
//! reader, and a reader that runs dry mid-block leaves it broken. So this
//! decoder buffers the entry's input itself and hands `ruzstd` one complete unit
//! at a time: a frame header, then one block (plus the frame's checksum after
//! the last block). It decodes the next block only once the previous one's
//! output is out, so memory stays at one window plus one block, however well the
//! entry compresses. Concatenated frames decode as one stream and skippable
//! frames are skipped, as libzstd does.

use std::{cmp, io::Read};

use ruzstd::decoding::{BlockDecodingStrategy, FrameDecoder};

use crate::{parse::Method, Error};

use super::{DecompressOutcome, Decompressor, HasMoreInput};

/// The first four bytes of a zstd frame.
const FRAME_MAGIC: u32 = 0xFD2F_B528;
/// A skippable frame's magic is this with any low nibble.
const SKIPPABLE_MAGIC: u32 = 0x184D_2A50;
/// The largest block a frame may hold (zstd spec § "Block_Maximum_Size").
const MAX_BLOCK_SIZE: usize = 128 * 1024;
/// The input held at once: always room for the largest unit (a block header,
/// a full block, and a checksum), so a buffered unit always completes.
const INPUT_CAP: usize = 2 * MAX_BLOCK_SIZE;

enum Phase {
    /// Between frames: the next bytes are a frame's magic, or the entry's end.
    FrameStart,
    /// Inside a frame, the next bytes a block header.
    Blocks { has_checksum: bool },
    /// Inside a skippable frame, this many bytes left to drop.
    Skipping(u64),
    /// The frame's last block is decoded; its output may still be draining.
    FrameDone { has_checksum: bool },
}

pub(crate) struct ZstdDec {
    decoder: FrameDecoder,
    /// Input taken from the fsm but not yet decoded: `input[start..]`.
    input: Vec<u8>,
    start: usize,
    phase: Phase,
    /// Whether any frame started, so a bare trailing byte can be told apart.
    saw_frame: bool,
}

impl ZstdDec {
    pub fn new() -> Result<Self, Error> {
        Ok(Self {
            decoder: FrameDecoder::new(),
            input: Vec::new(),
            start: 0,
            phase: Phase::FrameStart,
            saw_frame: false,
        })
    }

    fn pending(&self) -> &[u8] {
        &self.input[self.start..]
    }

    /// Takes as much of `in_buf` as fits under [`INPUT_CAP`].
    fn take_input(&mut self, in_buf: &[u8]) -> usize {
        if self.start > 0 {
            self.input.drain(..self.start);
            self.start = 0;
        }
        let n = cmp::min(in_buf.len(), INPUT_CAP - self.input.len());
        self.input.extend_from_slice(&in_buf[..n]);
        n
    }

    /// Decodes the next buffered unit. `Ok(false)` means it isn't all here yet
    /// (or the stream ended cleanly); with `input_done`, a partial unit is an
    /// error.
    fn step(&mut self, input_done: bool) -> Result<bool, Error> {
        let pending = &self.input[self.start..];
        let incomplete = |what: &str| {
            if input_done {
                Err(dec_err(format!("the entry ends inside a zstd {what}")))
            } else {
                Ok(false)
            }
        };
        match self.phase {
            Phase::FrameStart => {
                if pending.is_empty() {
                    return Ok(false);
                }
                if pending.len() < 4 {
                    // Some writers leave one stray byte past the last frame
                    // (upstream's `found-me-zstd.zip` corpus case); libzstd's
                    // stream API never looked at it.
                    if input_done && pending.len() == 1 && self.saw_frame {
                        self.start += 1;
                        return Ok(false);
                    }
                    return incomplete("frame header");
                }
                let magic = u32::from_le_bytes([pending[0], pending[1], pending[2], pending[3]]);
                if magic & 0xFFFF_FFF0 == SKIPPABLE_MAGIC {
                    if pending.len() < 8 {
                        return incomplete("skippable frame header");
                    }
                    let len = u32::from_le_bytes([pending[4], pending[5], pending[6], pending[7]]);
                    self.start += 8;
                    self.phase = Phase::Skipping(u64::from(len));
                    return Ok(true);
                }
                if magic != FRAME_MAGIC {
                    return Err(dec_err("not a zstd frame"));
                }
                let Some(&descriptor) = pending.get(4) else {
                    return incomplete("frame header");
                };
                let header_len = frame_header_len(descriptor);
                if pending.len() < header_len {
                    return incomplete("frame header");
                }
                let mut header = &pending[..header_len];
                self.decoder.reset(&mut header).map_err(dec_err)?;
                self.start += header_len - header.len();
                self.saw_frame = true;
                self.phase = Phase::Blocks {
                    has_checksum: descriptor & 0b100 != 0,
                };
                Ok(true)
            }
            Phase::Skipping(left) => {
                if left == 0 {
                    self.phase = Phase::FrameStart;
                    return Ok(true);
                }
                if pending.is_empty() {
                    return incomplete("skippable frame");
                }
                let n = cmp::min(left, pending.len() as u64);
                self.start += n as usize;
                self.phase = Phase::Skipping(left - n);
                Ok(true)
            }
            Phase::Blocks { has_checksum } => {
                if pending.len() < 3 {
                    return incomplete("block header");
                }
                let header = u32::from_le_bytes([pending[0], pending[1], pending[2], 0]);
                let last = header & 1 != 0;
                let size = (header >> 3) as usize;
                if size > MAX_BLOCK_SIZE {
                    return Err(dec_err(format!("a zstd block of {size} bytes, past the 128 KiB maximum")));
                }
                let body = match (header >> 1) & 0b11 {
                    0 | 2 => size, // raw, compressed
                    1 => 1,        // RLE: one byte, repeated `size` times
                    _ => return Err(dec_err("a zstd block of the reserved type")),
                };
                let unit = 3 + body + if last && has_checksum { 4 } else { 0 };
                if pending.len() < unit {
                    return incomplete("block");
                }
                let mut block = &pending[..unit];
                self.decoder
                    .decode_blocks(&mut block, BlockDecodingStrategy::UptoBlocks(1))
                    .map_err(dec_err)?;
                self.start += unit - block.len();
                if last {
                    self.phase = Phase::FrameDone { has_checksum };
                }
                Ok(true)
            }
            Phase::FrameDone { has_checksum } => {
                // Reached only once the frame's output is fully drained.
                if has_checksum {
                    let expected = self.decoder.get_checksum_from_data();
                    if expected != self.decoder.get_calculated_checksum() {
                        return Err(dec_err("zstd frame checksum mismatch"));
                    }
                }
                self.phase = Phase::FrameStart;
                Ok(true)
            }
        }
    }
}

/// The length of a frame header from its descriptor byte (zstd spec §
/// "Frame_Header"): magic, descriptor, window descriptor unless single-segment,
/// dictionary ID, and frame content size.
fn frame_header_len(descriptor: u8) -> usize {
    let single_segment = descriptor & 0b10_0000 != 0;
    let window = if single_segment { 0 } else { 1 };
    let dict_id = [0, 1, 2, 4][usize::from(descriptor & 0b11)];
    let content_size = match descriptor >> 6 {
        0 => usize::from(single_segment),
        1 => 2,
        2 => 4,
        _ => 8,
    };
    4 + 1 + window + dict_id + content_size
}

impl Decompressor for ZstdDec {
    fn decompress(
        &mut self,
        in_buf: &[u8],
        out: &mut [u8],
        has_more_input: HasMoreInput,
    ) -> Result<DecompressOutcome, Error> {
        let bytes_read = self.take_input(in_buf);
        let input_done = matches!(has_more_input, HasMoreInput::No) && bytes_read == in_buf.len();
        tracing::trace!(bytes_read, pending = self.pending().len(), input_done, "decompress");

        loop {
            if matches!(self.phase, Phase::Blocks { .. } | Phase::FrameDone { .. }) {
                let bytes_written = self.decoder.read(out).map_err(dec_err)?;
                if bytes_written > 0 {
                    return Ok(DecompressOutcome {
                        bytes_read,
                        bytes_written,
                    });
                }
            }
            if !self.step(input_done)? {
                return Ok(DecompressOutcome {
                    bytes_read,
                    bytes_written: 0,
                });
            }
        }
    }
}

fn dec_err(e: impl std::fmt::Display) -> Error {
    Error::Decompression {
        method: Method::Zstd,
        msg: e.to_string(),
    }
}
