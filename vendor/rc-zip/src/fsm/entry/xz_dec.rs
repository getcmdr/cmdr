//! Zip method 95 (xz), decoded by the pure-Rust `lzma-rust2` (Cmdr patch: see
//! `CMDR-PATCH.md`; upstream doesn't decode xz entries).
//!
//! `lzma-rust2`'s `XzStream` is sans-IO already: it takes whatever input and
//! output space it's handed and keeps its own place, so this is a thin adapter.
//! Concatenated streams and stream padding decode as one stream, as `xz` does.

use std::io;

use lzma_rust2::{Action, Status, XzStream};

use crate::{parse::Method, Error};

use super::{DecompressOutcome, Decompressor, HasMoreInput};

/// The most an xz block's LZMA2 decoder may need, in KiB: a 256 MiB dictionary
/// plus the decoder's own state. A block naming a bigger dictionary fails before
/// anything is allocated, as an `OutOfMemory` I/O error. Cmdr's tar reader caps
/// `.tar.xz` the same (its `XZ_MEMORY_LIMIT_KIB` asserts the two agree).
pub const XZ_MEMORY_LIMIT_KIB: u32 = 256 * 1024 + 1024;

pub(crate) struct XzDec {
    stream: XzStream,
    finished: bool,
}

impl XzDec {
    pub fn new() -> Self {
        Self {
            stream: XzStream::new_mem_limit(true, XZ_MEMORY_LIMIT_KIB),
            finished: false,
        }
    }
}

impl Decompressor for XzDec {
    fn decompress(
        &mut self,
        in_buf: &[u8],
        out: &mut [u8],
        has_more_input: HasMoreInput,
    ) -> Result<DecompressOutcome, Error> {
        if self.finished {
            if !in_buf.is_empty() {
                return Err(dec_err("data after the end of the xz stream"));
            }
            return Ok(DecompressOutcome::default());
        }
        let action = match has_more_input {
            HasMoreInput::Yes => Action::Run,
            HasMoreInput::No => Action::Finish,
        };
        let result = self
            .stream
            .process(in_buf, out, action)
            .map_err(map_xz_err)?;
        let outcome = DecompressOutcome {
            bytes_read: result.bytes_consumed,
            bytes_written: result.bytes_produced,
        };
        match result.status {
            Status::StreamEnd => self.finished = true,
            Status::Ok => {
                // Told the input ends, and no progress either way: the stream
                // stops short of its end (the fsm would read that as a clean
                // finish and fail on the size instead).
                if action == Action::Finish && outcome.bytes_read == 0 && outcome.bytes_written == 0
                {
                    return Err(dec_err("the entry ends inside the xz stream"));
                }
            }
        }
        Ok(outcome)
    }
}

/// A dictionary past [`XZ_MEMORY_LIMIT_KIB`] stays an `OutOfMemory` I/O error,
/// so the caller can tell "too big to decode" from corrupt data by its kind.
fn map_xz_err(err: io::Error) -> Error {
    if err.kind() == io::ErrorKind::OutOfMemory {
        Error::IO(err)
    } else {
        dec_err(err.to_string())
    }
}

fn dec_err(msg: impl Into<String>) -> Error {
    Error::Decompression {
        method: Method::Xz,
        msg: msg.into(),
    }
}
