//! The one seam onto `compcol`'s LHA decoders (`-lh1-`, `-lh2-`, `-lh4-` to
//! `-lh7-`), so swapping the decoder touches this file alone.
//!
//! `compcol` 0.8.0's LHA decoder BUFFERS a member's whole compressed payload
//! before it decodes anything (the static-Huffman methods have no in-band end
//! but a block boundary), and `-lh1-` / `-lh2-` also build their whole output
//! before handing it out (verified by reading `compcol/src/lha/mod.rs`,
//! 2026-11-28). So a member's memory cost is its compressed size, plus its
//! decoded size for those two, and [`open`] refuses one past
//! [`MAX_BUFFERED_BYTES`] as `TooLarge` before reading a byte. Output reaches the
//! caller in its own buffers either way, so the chunked pump above stays bounded.

use std::io::Read;

use compcol::lha::{DecoderConfig, Lh1, Lh2, Lh4, Lh5, Lh6, Lh7};
use compcol::{Algorithm, Decoder};

use super::error::ArchiveError;
use super::lha_header::Method;

/// The most a member may make the decoder hold: its compressed bytes (every
/// compressed method), and its decoded bytes too for `-lh1-` and `-lh2-`. 256
/// MiB is far past what LHA was used for (its base size fields are 32-bit, and
/// the archives people still have are floppy- and BBS-sized), and keeps a
/// hostile header from asking for gigabytes.
pub(super) const MAX_BUFFERED_BYTES: u64 = 256 * 1024 * 1024;

/// A reader over the decoded bytes of a member stored with `method`, reading its
/// `compressed_size` stored bytes from `raw`. `original_size` (the header's) ends
/// the size-terminated methods and stops every other one at exactly that many.
/// A method this build can't decode is `Unsupported`, and one that would buffer
/// past the cap `TooLarge`, both before anything is read.
pub(super) fn open(
    method: Method,
    method_id: &[u8; 5],
    raw: impl Read + Send + 'static,
    compressed_size: u64,
    original_size: u64,
) -> Result<Box<dyn Read + Send>, ArchiveError> {
    Ok(match method {
        Method::Stored | Method::Directory => Box::new(raw),
        Method::Lh1 => reader(
            raw,
            Lh1::decoder_with(config(compressed_size.max(original_size), original_size)?),
        ),
        Method::Lh2 => reader(
            raw,
            Lh2::decoder_with(config(compressed_size.max(original_size), original_size)?),
        ),
        Method::Lh4 => reader(raw, Lh4::decoder_with(config(compressed_size, original_size)?)),
        Method::Lh5 => reader(raw, Lh5::decoder_with(config(compressed_size, original_size)?)),
        Method::Lh6 => reader(raw, Lh6::decoder_with(config(compressed_size, original_size)?)),
        Method::Lh7 => reader(raw, Lh7::decoder_with(config(compressed_size, original_size)?)),
        Method::Unsupported => {
            return Err(ArchiveError::Unsupported(format!(
                "LHA method {}",
                String::from_utf8_lossy(method_id)
            )));
        }
    })
}

/// The decoder's config for a member that makes it hold `buffered` bytes and
/// decodes to `original_size`, or `TooLarge` past the cap (or past a `usize`,
/// on a 32-bit target).
fn config(buffered: u64, original_size: u64) -> Result<DecoderConfig, ArchiveError> {
    let too_large = || {
        ArchiveError::TooLarge(format!(
            "an LHA member needs a {buffered}-byte buffer, past the {MAX_BUFFERED_BYTES}-byte limit"
        ))
    };
    if buffered > MAX_BUFFERED_BYTES {
        return Err(too_large());
    }
    Ok(DecoderConfig::with_len(
        usize::try_from(original_size).map_err(|_| too_large())?,
    ))
}

fn reader(raw: impl Read + Send + 'static, decoder: impl Decoder + Send + 'static) -> Box<dyn Read + Send> {
    Box::new(compcol::io::DecoderReader::new(raw, decoder))
}

/// Types a decoder failure carried in an `io::Error`, by the codec's own error
/// value (never its message): a stream that ends early or doesn't decode is a
/// damaged member. `None` when the error isn't the codec's.
pub(super) fn classify(err: &std::io::Error) -> Option<ArchiveError> {
    let codec = err.get_ref()?.downcast_ref::<compcol::Error>()?;
    Some(match codec {
        compcol::Error::OutputLimitExceeded => ArchiveError::TooLarge(codec.to_string()),
        compcol::Error::Unsupported => ArchiveError::Unsupported(codec.to_string()),
        _ => ArchiveError::Corrupt(format!("LHA data: {codec}")),
    })
}
