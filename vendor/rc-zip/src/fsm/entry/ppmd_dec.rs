//! Zip method 98 (PPMd var. I rev. 1, what 7-Zip and WinZip write), decoded by
//! the pure-Rust `ppmd-rust` (Cmdr patch: see `CMDR-PATCH.md`; upstream doesn't
//! decode PPMd entries).
//!
//! The entry starts with two little-endian property bytes (APPNOTE 5.10.6):
//! bits 0–3 the model order minus one, bits 4–11 the model memory in MiB minus
//! one, bits 12–15 the restore method (0 restart, 1 cut off). The range-coded
//! stream follows.
//!
//! `Ppmd8Decoder` pulls its input from a reader one byte at a time, and a
//! reader that runs dry mid-symbol leaves it broken. So this decoder buffers the
//! entry's input and, until the fsm says no more is coming, decodes only as
//! many symbols as the buffered input is sure to cover: one symbol reads at
//! most [`MAX_INPUT_PER_SYMBOL`] bytes. The output stops at the entry's
//! uncompressed size, since the zip format doesn't promise an end marker.

use std::{cmp, io};

use ppmd_rust::{Ppmd8Decoder, RestoreMethod, PPMD8_MAX_ORDER, PPMD8_MIN_ORDER};

use crate::{parse::Method, Error};

use super::{DecompressOutcome, Decompressor, HasMoreInput};

/// The input held at once.
const INPUT_CAP: usize = 64 * 1024;

/// The most input one decoded symbol can read, with headroom. A symbol visits at
/// most one context per model order plus the root (17), the range decoder
/// renormalizes once per context visited plus once at the end, and one
/// renormalization reads at most five bytes of a valid stream: about 90 bytes.
/// A corrupt stream may read more; the decoder then starves, which is an error.
const MAX_INPUT_PER_SYMBOL: usize = 256;

/// The property bytes, then the four bytes the range decoder starts from.
const HEADER_LEN: usize = 2;
const RANGE_DECODER_INIT_LEN: usize = 4;

/// The entry's input not yet decoded, read by the decoder through [`io::Read`].
#[derive(Default)]
struct Input {
    bytes: Vec<u8>,
    start: usize,
    /// Set when the decoder asked for a byte none was buffered for.
    starved: bool,
}

impl Input {
    fn pending(&self) -> usize {
        self.bytes.len() - self.start
    }

    /// Takes as much of `in_buf` as fits under [`INPUT_CAP`].
    fn take(&mut self, in_buf: &[u8]) -> usize {
        if self.start > 0 {
            self.bytes.drain(..self.start);
            self.start = 0;
        }
        let n = cmp::min(in_buf.len(), INPUT_CAP - self.bytes.len());
        self.bytes.extend_from_slice(&in_buf[..n]);
        n
    }
}

impl io::Read for Input {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = cmp::min(buf.len(), self.pending());
        if n == 0 && !buf.is_empty() {
            self.starved = true;
        }
        buf[..n].copy_from_slice(&self.bytes[self.start..self.start + n]);
        self.start += n;
        Ok(n)
    }
}

#[derive(Default)]
enum State {
    /// Before the decoder exists: the properties and range decoder start may
    /// still be arriving.
    Header(Input),
    Decoding(Box<Ppmd8Decoder<Input>>),
    /// All output is out; any input left (an end marker, the range coder's
    /// flush bytes) is dropped.
    Done,
    #[default]
    Transition,
}

pub(crate) struct PpmdDec {
    state: State,
    /// Output still to come, when the entry's size is known.
    remaining: Option<u64>,
    /// Whether the fsm handed over the entry's last input byte.
    input_done: bool,
}

impl PpmdDec {
    pub fn new(uncompressed_size: Option<u64>) -> Self {
        Self {
            state: State::Header(Input::default()),
            remaining: uncompressed_size,
            input_done: false,
        }
    }

    fn input_mut(&mut self) -> Option<&mut Input> {
        match &mut self.state {
            State::Header(input) => Some(input),
            State::Decoding(decoder) => Some(decoder.get_mut()),
            State::Done | State::Transition => None,
        }
    }

    /// Takes what fits of `in_buf`, noting when its last byte is in.
    fn take_input(&mut self, in_buf: &[u8], has_more_input: &HasMoreInput) -> usize {
        let taken = self.input_mut().map_or(0, |input| input.take(in_buf));
        if matches!(has_more_input, HasMoreInput::No) && taken == in_buf.len() {
            self.input_done = true;
        }
        taken
    }

    /// Builds the decoder once its properties and the range decoder's start are
    /// buffered. `Ok(false)` means they aren't yet.
    fn start_decoder(&mut self) -> Result<bool, Error> {
        let State::Header(input) = &self.state else {
            return Ok(true);
        };
        if input.pending() < HEADER_LEN + RANGE_DECODER_INIT_LEN {
            return if self.input_done {
                Err(dec_err("the entry ends inside the PPMd header"))
            } else {
                Ok(false)
            };
        }
        let State::Header(mut input) = std::mem::take(&mut self.state) else {
            unreachable!()
        };
        let at = input.start;
        let props = u16::from_le_bytes([input.bytes[at], input.bytes[at + 1]]);
        input.start += HEADER_LEN;

        let order = u32::from(props & 0x0F) + 1;
        // At most 256 MiB, the field's ceiling (and what `7z -mmem=256m` writes).
        // That matches the xz dictionary cap, so no lower cap applies; the
        // decoder allocates it up front, and a refused allocation is typed below.
        let mem_size = (u32::from((props >> 4) & 0xFF) + 1) << 20;
        let restore = match props >> 12 {
            0 => RestoreMethod::Restart,
            1 => RestoreMethod::CutOff,
            other => return Err(dec_err(format!("unknown PPMd restore method {other}"))),
        };
        if !(PPMD8_MIN_ORDER..=PPMD8_MAX_ORDER).contains(&order) {
            return Err(dec_err(format!("PPMd model order {order} is out of range")));
        }
        let decoder =
            Ppmd8Decoder::new(input, order, mem_size, restore).map_err(|err| match err {
                ppmd_rust::Error::MemoryAllocation => Error::IO(io::Error::new(
                    io::ErrorKind::OutOfMemory,
                    format!(
                        "the PPMd model's {} MiB could not be allocated",
                        mem_size >> 20
                    ),
                )),
                ppmd_rust::Error::RangeDecoderInitialization => {
                    dec_err("invalid PPMd stream start")
                }
                ppmd_rust::Error::InvalidParameter => dec_err("invalid PPMd parameters"),
                ppmd_rust::Error::IoError(err) => dec_err(err.to_string()),
            })?;
        self.state = State::Decoding(Box::new(decoder));
        Ok(true)
    }

    /// Decodes into `out`, as far as the buffered input is sure to reach.
    /// Returns the bytes written.
    fn decode(&mut self, out: &mut [u8]) -> Result<usize, Error> {
        let State::Decoding(decoder) = &mut self.state else {
            return Ok(0);
        };
        let mut budget = out.len();
        if let Some(remaining) = self.remaining {
            budget = cmp::min(budget, usize::try_from(remaining).unwrap_or(usize::MAX));
        }
        if !self.input_done {
            budget = cmp::min(budget, decoder.get_ref().pending() / MAX_INPUT_PER_SYMBOL);
        }
        if budget == 0 {
            return Ok(0);
        }

        let written = io::Read::read(decoder.as_mut(), &mut out[..budget])
            .map_err(|err| dec_err(err.to_string()))?;
        let starved = decoder.get_ref().starved;
        if let Some(remaining) = self.remaining.as_mut() {
            *remaining -= written as u64;
        }

        if starved && !self.input_done {
            return Err(dec_err(
                "a PPMd symbol read more input than any valid one can",
            ));
        }
        let reached_size = self.remaining == Some(0);
        // A zero-length read with room asked for means the decoder stopped: an
        // end marker, or the input ran out.
        let stopped = written == 0 || starved;
        if reached_size || (stopped && self.remaining.is_none()) {
            self.state = State::Done;
        } else if stopped {
            return Err(dec_err("the PPMd stream ends before the entry's size"));
        }
        Ok(written)
    }
}

impl Decompressor for PpmdDec {
    fn decompress(
        &mut self,
        in_buf: &[u8],
        out: &mut [u8],
        has_more_input: HasMoreInput,
    ) -> Result<DecompressOutcome, Error> {
        if self.remaining == Some(0) && matches!(self.state, State::Header(_)) {
            // An empty entry: nothing to decode, whatever its bytes hold.
            self.state = State::Done;
        }
        if matches!(self.state, State::Done) {
            return Ok(DecompressOutcome {
                bytes_read: in_buf.len(),
                bytes_written: 0,
            });
        }

        let mut outcome = DecompressOutcome::default();
        loop {
            outcome.bytes_read += self.take_input(&in_buf[outcome.bytes_read..], &has_more_input);
            if !self.start_decoder()? {
                return Ok(outcome);
            }
            let written = self.decode(&mut out[outcome.bytes_written..])?;
            outcome.bytes_written += written;
            if matches!(self.state, State::Done) {
                // Whatever follows the last symbol is dropped.
                outcome.bytes_read = in_buf.len();
                return Ok(outcome);
            }
            let more_input = outcome.bytes_read < in_buf.len();
            if (written == 0 && !more_input) || outcome.bytes_written == out.len() {
                return Ok(outcome);
            }
        }
    }
}

fn dec_err(msg: impl Into<String>) -> Error {
    Error::Decompression {
        method: Method::Ppmd,
        msg: msg.into(),
    }
}
