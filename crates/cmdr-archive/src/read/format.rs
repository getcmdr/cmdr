//! The pure-Rust stream decoders: what unwraps a compressed tar's outer stream
//! and a single compressed file (`notes.txt.gz`) alike.
//!
//! Which format a name denotes lives in `cmdr_fs::archive_format` (so
//! `FileEntry.is_archive` can reach it) and is re-exported here, so this module
//! stays the one import site for "format + decoder".
//!
//! Every codec is a pull-model [`Read`] decoder driven on the producer's
//! `spawn_blocking` thread, so the whole-file decompress streams in bounded
//! chunks and never whole-buffers (principle 5). All decoders are pure-Rust
//! (`flate2`/`miniz_oxide`, `bzip2`/`libbz2-rs-sys`, `lzma-rust2`, `ruzstd`,
//! `lz4rip`, `brotli-decompressor`, `compcol`), and every one's working memory is
//! bounded whatever the stream claims (DETAILS § "Resource caps").

use std::io::{BufRead, BufReader, Read};

use super::error::ArchiveError;

pub use cmdr_fs::archive_format::{
    ArchiveFormat, Compression, TarCodec, decompressed_name, format_for_name, format_for_path,
};

/// The most memory one xz block's LZMA2 decoder may ask for, in KiB: a 256 MiB
/// dictionary plus 1 MiB for the decoder's own buffers. The block header names its
/// dictionary (up to 4 GiB) and the decoder's window grows with the output up to it,
/// so without a cap a small hostile stream that expands far decides how much real
/// memory one read holds (`lzma-rust2` 0.25, `LzDecoder::grow_to`).
///
/// 256 MiB is four times the largest preset (`xz -9` / `-9e` and 7-Zip's Ultra all
/// use 64 MiB), so everything written with presets opens. Refused: only a stream
/// made with a hand-set dictionary past 256 MiB (`--lzma2=dict=1GiB`; liblzma allows
/// up to 1.5 GiB), which costs a user that much RAM to open anyway. Over the cap the
/// decoder refuses before allocating with `io::ErrorKind::OutOfMemory`, which
/// `ArchiveError` types as `TooLarge`.
pub(super) const XZ_MEMORY_LIMIT_KIB: u32 = 256 * 1024 + 1024;

// A zip's xz entries (method 95) decode in the vendored `rc-zip`, under its own copy
// of this cap: one limit for xz, however it's wrapped.
const _: () = assert!(XZ_MEMORY_LIMIT_KIB == rc_zip::fsm::XZ_MEMORY_LIMIT_KIB);

/// The input buffer under the decoders that read their source a few bytes at a
/// time (zstd's frame walk, brotli). A remote source pays a round trip per read,
/// so this sets how many bytes one costs.
const DECODER_INPUT_BUFFER: usize = 64 * 1024;

/// Wraps `reader` (the raw archive bytes) in the streaming decoder for `codec`,
/// yielding the decompressed tar byte stream. `Plain` passes through.
pub(super) fn open_tar_decoder<'a>(
    codec: TarCodec,
    reader: Box<dyn Read + Send + 'a>,
) -> Result<Box<dyn Read + Send + 'a>, ArchiveError> {
    match codec.compression() {
        None => Ok(reader),
        Some(compression) => open_decoder(compression, reader),
    }
}

/// Wraps `reader` (compressed bytes) in the streaming decoder for `compression`.
/// Every codec reads a whole concatenated file as ONE stream, the way its CLI
/// does (`gzip -c a b`, `cat a.zst b.zst`, `xz` streams, LZ4 frames), so a
/// concatenation never ends early at its first member.
pub(super) fn open_decoder<'a>(
    compression: Compression,
    reader: Box<dyn Read + Send + 'a>,
) -> Result<Box<dyn Read + Send + 'a>, ArchiveError> {
    Ok(match compression {
        Compression::Gzip => Box::new(flate2::read::MultiGzDecoder::new(reader)),
        Compression::Bzip2 => Box::new(bzip2::read::MultiBzDecoder::new(reader)),
        Compression::Xz => Box::new(lzma_rust2::XzReader::new_mem_limit(reader, true, XZ_MEMORY_LIMIT_KIB)),
        Compression::Zstd => Box::new(ZstdFrames::new(BufReader::with_capacity(DECODER_INPUT_BUFFER, reader))?),
        // Frames concatenate by default; each block is at most 4 MiB by the format.
        Compression::Lz4 => Box::new(lz4rip::frame::FrameDecoder::new(reader)),
        // The format caps the window at 16 MiB (`brotli-decompressor` refuses the
        // large-window extension), and that's all the history it keeps.
        Compression::Brotli => Box::new(brotli_decompressor::Decompressor::new(reader, DECODER_INPUT_BUFFER)),
        // The LZW table caps at 2^16 codes, whatever the header's maxbits says.
        Compression::Lzw => Box::new(compcol::io::DecoderReader::new(reader, compcol::lzw::Decoder::new())),
    })
}

/// A zstd decoder over EVERY frame in `source`, as `zstd -d` reads a
/// concatenation (`cat a.zst b.zst`, or `pzstd`'s per-chunk frames): `ruzstd`'s
/// own `StreamingDecoder` ends at its first frame. Skippable frames are skipped,
/// and a frame's content checksum, when it carries one, is checked.
///
/// The window is `ruzstd`'s default cap (128 MiB, `zstd -d`'s own default
/// without `--long`); a frame asking for more fails as `TooLarge`.
struct ZstdFrames<R> {
    source: R,
    decoder: ruzstd::decoding::FrameDecoder,
    /// Whether the current frame's end has been handled (checksum checked and
    /// the next frame looked for), so a drained decoder isn't asked twice.
    exhausted: bool,
}

impl<R: BufRead> ZstdFrames<R> {
    fn new(mut source: R) -> Result<Self, ArchiveError> {
        let mut decoder = ruzstd::decoding::FrameDecoder::new();
        if !start_frame(&mut decoder, &mut source).map_err(ArchiveError::from)? {
            return Err(ArchiveError::Corrupt("zstd: no frame".to_string()));
        }
        Ok(Self {
            source,
            decoder,
            exhausted: false,
        })
    }
}

/// Starts the next real frame in `source` on `decoder`, skipping skippable
/// frames. `Ok(false)` at a clean end of input (nothing more to decode).
fn start_frame(decoder: &mut ruzstd::decoding::FrameDecoder, source: &mut impl BufRead) -> std::io::Result<bool> {
    use ruzstd::decoding::errors::{FrameDecoderError, ReadFrameHeaderError};
    loop {
        if source.fill_buf()?.is_empty() {
            return Ok(false);
        }
        match decoder.reset(&mut *source) {
            Ok(()) => return Ok(true),
            Err(FrameDecoderError::ReadFrameHeaderError(ReadFrameHeaderError::SkipFrame { length, .. })) => {
                let skipped = std::io::copy(&mut source.by_ref().take(u64::from(length)), &mut std::io::sink())?;
                if skipped != u64::from(length) {
                    return Err(std::io::ErrorKind::UnexpectedEof.into());
                }
            }
            Err(FrameDecoderError::WindowSizeTooBig { requested, max }) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::OutOfMemory,
                    format!("zstd window past the cap: asked for {requested}, allowed {max}"),
                ));
            }
            Err(err) => return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, err)),
        }
    }
}

impl<R: BufRead> Read for ZstdFrames<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        use ruzstd::decoding::BlockDecodingStrategy;
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            if self.decoder.can_collect() > 0 {
                return self.decoder.read(buf);
            }
            if !self.decoder.is_finished() {
                self.decoder
                    .decode_blocks(&mut self.source, BlockDecodingStrategy::UptoBlocks(1))
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
                continue;
            }
            if self.exhausted {
                return Ok(0);
            }
            // The frame is decoded and drained: check it, then move to the next.
            if let (Some(stored), Some(computed)) = (
                self.decoder.get_checksum_from_data(),
                self.decoder.get_calculated_checksum(),
            ) && stored != computed
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "zstd frame checksum mismatch",
                ));
            }
            if !start_frame(&mut self.decoder, &mut self.source)? {
                self.exhausted = true;
                return Ok(0);
            }
        }
    }
}

#[cfg(test)]
#[path = "format_test.rs"]
mod tests;
