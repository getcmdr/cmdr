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

use super::damage::InputFaults;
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
/// The largest window a RAR 5 decoder may allocate, in bytes: 1 GiB, compcol's own
/// maximum, so every archive up to `rar -md1g` opens. The decoder allocates (and
/// zeroes) its window up front, from a few header bits, so without a cap a
/// hostile header costs that much memory before a byte decodes; and compcol
/// silently clamps a larger request, which would turn a real archive's long
/// distances into `Corrupt`. The window is sized down toward the data's unpacked
/// size first (`rar/decode.rs`), so the cap only bites an archive that really uses
/// a dictionary over 1 GiB on data over 1 GiB (RAR 7's `-md2g`+), which refuses
/// `TooLarge`. It's per decoder: N concurrent reads can hold N windows.
pub(super) const RAR5_WINDOW_LIMIT: u64 = 1 << 30;

/// The largest PPMd model a RAR 2.9–4.x member may ask for: 128 MiB, the most
/// `rar`'s own switch takes (`-mc<order>:<MiB>t+`, "1-128", per the RAR manual, read
/// 2026-12-24), so every archive a RAR writer made reads. One byte of the compressed
/// data sizes the model, up to 256 MiB, and the decoder allocates and zeroes it whole,
/// so without a cap two bytes cost that much memory. compcol checks it at every block,
/// before allocating; the answer is `TooLarge` (`rar/decode.rs`). It's per decoder: N
/// concurrent reads can hold N models.
pub(super) const RAR3_PPMD_MEMORY_LIMIT: usize = 128 << 20;

/// The most bytes a RAR entry of UNKNOWN size (RAR 5 file flag 0x8, what `rar -si`
/// writes) may unpack to, for `packed` bytes of data: 2,048 times its packed size,
/// and never under 4 GiB. Past it, `TooLarge`.
///
/// Why: such an entry has no output bound at all. Its size field must be ignored,
/// the window doesn't bound output, and compcol's `rar5` has no working output
/// limit, so it runs to the stream's last-block flag, wherever a hostile stream
/// puts it: a decompression bomb. The ratio is far past what real data reaches
/// (text and logs pack 5–50x, a mostly-empty disk image a few hundred), while a
/// bomb's output still stays proportional to what the user chose to copy. The
/// floor keeps a small `rar -si` archive of something very repetitive working.
/// The copy's free-space check can't help here (the size is unknown), so this is
/// what stops one from filling a disk; a write that outgrows the room fails as a
/// full disk, its temp dropped with it.
pub(super) fn rar_unknown_size_limit(packed: u64) -> u64 {
    const RATIO: u64 = 2048;
    const FLOOR: u64 = 4 << 30;
    packed.saturating_mul(RATIO).max(FLOOR)
}

/// The highest RAR 5 key-derivation exponent: 2^24 PBKDF2 iterations, already
/// seconds of CPU per derivation (rarchive draws the same line; `rar` writes 15).
/// A header asks for `2^lg2_count` iterations with one byte, so without a cap a
/// hostile entry costs hours. Higher refuses `TooLarge` before deriving.
pub(super) const RAR_KDF_MAX_LG2_COUNT: u8 = 24;

/// The most distinct keys one operation (a listing, a read, a one-pass extract)
/// derives: 64. RAR writes one salt per archiving session, so a real archive
/// needs one per `rar a` run that added to it; a hostile one could give each of
/// 10,000 entries its own salt at the top cost (hours for a folder copy), or each
/// RAR 4 header-encrypted block its own (2^18 SHA-1 rounds each, minutes before a
/// listing shows). Past it, `TooLarge`.
pub(super) const RAR_KDF_MAX_DERIVATIONS: usize = 64;

/// Wraps `reader` (the raw archive bytes) in the streaming decoder for `codec`,
/// yielding the decompressed tar byte stream. `Plain` passes through. A name that
/// may mean two compressions (`.taz`) takes the one whose magic the stream starts
/// with, by the boundary confirm's own check; with neither, the first, whose
/// decoder then refuses the stream as `Corrupt`.
pub(super) fn open_tar_decoder<'a>(
    codec: TarCodec,
    mut reader: Box<dyn Read + Send + 'a>,
) -> Result<Box<dyn Read + Send + 'a>, ArchiveError> {
    match codec.compressions() {
        [] => Ok(reader),
        [compression] => open_decoder(*compression, reader),
        candidates @ [first, ..] => {
            let head = read_head(&mut reader, MAGIC_PEEK_LEN)?;
            let compression = candidates
                .iter()
                .copied()
                .find(|candidate| crate::boundary::bytes_match_compression_magic(*candidate, &head))
                .unwrap_or(*first);
            open_decoder(compression, Box::new(std::io::Cursor::new(head).chain(reader)))
        }
    }
}

/// How many leading bytes pick between a name's candidate compressions: the
/// longest fixed signature among them (xz's six).
const MAGIC_PEEK_LEN: usize = 6;

/// Up to `len` bytes from the front of `reader`, fewer only at its end.
fn read_head(reader: &mut impl Read, len: usize) -> Result<Vec<u8>, ArchiveError> {
    let mut head = Vec::with_capacity(len);
    reader.by_ref().take(len as u64).read_to_end(&mut head)?;
    Ok(head)
}

/// Wraps `reader` (compressed bytes) in the streaming decoder for `compression`.
/// Every codec reads a whole concatenated file as ONE stream, the way its CLI
/// does (`gzip -c a b`, `cat a.zst b.zst`, `xz` streams, LZ4 frames), so a
/// concatenation never ends early at its first member.
///
/// A stream that ends early or doesn't decode fails `Corrupt`, whichever
/// `io::ErrorKind` its decoder says it with, while a failure of `reader` itself
/// stays the fault it is (`super::damage`).
pub(super) fn open_decoder<'a>(
    compression: Compression,
    reader: Box<dyn Read + Send + 'a>,
) -> Result<Box<dyn Read + Send + 'a>, ArchiveError> {
    let faults = InputFaults::default();
    let reader = faults.tap(reader);
    let decoder: Box<dyn Read + Send + 'a> = match compression {
        Compression::Gzip => Box::new(flate2::read::MultiGzDecoder::new(reader)),
        Compression::Bzip2 => Box::new(bzip2::read::MultiBzDecoder::new(reader)),
        Compression::Xz => Box::new(lzma_rust2::XzReader::new_mem_limit(reader, true, XZ_MEMORY_LIMIT_KIB)),
        Compression::Zstd => Box::new(
            ZstdFrames::new(BufReader::with_capacity(DECODER_INPUT_BUFFER, reader))
                .map_err(|err| ArchiveError::from(faults.classify(err)))?,
        ),
        // Frames concatenate by default; each block is at most 4 MiB by the format.
        Compression::Lz4 => Box::new(lz4rip::frame::FrameDecoder::new(reader)),
        // The format caps the window at 16 MiB (`brotli-decompressor` refuses the
        // large-window extension), and that's all the history it keeps.
        Compression::Brotli => Box::new(brotli_decompressor::Decompressor::new(reader, DECODER_INPUT_BUFFER)),
        // The LZW table caps at 2^16 codes, whatever the header's maxbits says.
        Compression::Lzw => Box::new(compcol::io::DecoderReader::new(reader, compcol::lzw::Decoder::new())),
    };
    Ok(Box::new(faults.guard(decoder)))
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
    fn new(mut source: R) -> std::io::Result<Self> {
        let mut decoder = ruzstd::decoding::FrameDecoder::new();
        if !start_frame(&mut decoder, &mut source)? {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "zstd: no frame"));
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

/// What decoding the start of a compressed stream from an in-memory prefix gave.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DecodedHead {
    /// The decoder produced these bytes: the `want` asked for, or fewer because the
    /// stream ended cleanly before that.
    Decoded(Vec<u8>),
    /// The prefix ran out before the decoder produced `want` bytes: more of the file
    /// might decide.
    RanDry,
    /// The bytes don't decode as `compression`.
    Corrupt,
}

/// Decodes up to `want` bytes from the start of the `compression` stream whose first
/// bytes are `prefix`, by the same decoders a real read uses ([`open_decoder`]).
/// `whole` says `prefix` is the entire file, so its end is the stream's end rather
/// than "read more". Bounded: it reads nothing but `prefix` and stops at `want`.
pub(crate) fn decode_head(compression: Compression, prefix: &[u8], whole: bool, want: usize) -> DecodedHead {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// The prefix as a reader that, when it isn't the whole file, says so at its end
    /// with an error (and a flag) instead of an end of stream.
    struct Prefix<'a> {
        rest: &'a [u8],
        whole: bool,
        ran_dry: Arc<AtomicBool>,
    }
    impl Read for Prefix<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.rest.is_empty() && !self.whole {
                self.ran_dry.store(true, Ordering::Relaxed);
                return Err(std::io::Error::other("the prefix ran out"));
            }
            let n = self.rest.len().min(buf.len());
            buf[..n].copy_from_slice(&self.rest[..n]);
            self.rest = &self.rest[n..];
            Ok(n)
        }
    }

    let ran_dry = Arc::new(AtomicBool::new(false));
    let reader = Prefix {
        rest: prefix,
        whole,
        ran_dry: Arc::clone(&ran_dry),
    };
    let verdict = |ran_dry: &AtomicBool| {
        if ran_dry.load(Ordering::Relaxed) {
            DecodedHead::RanDry
        } else {
            DecodedHead::Corrupt
        }
    };
    let Ok(mut decoder) = open_decoder(compression, Box::new(reader)) else {
        return verdict(&ran_dry);
    };
    let mut out = vec![0u8; want];
    let mut filled = 0;
    while filled < want {
        match decoder.read(&mut out[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return verdict(&ran_dry),
        }
    }
    out.truncate(filled);
    DecodedHead::Decoded(out)
}

#[cfg(test)]
#[path = "format_test.rs"]
mod tests;
