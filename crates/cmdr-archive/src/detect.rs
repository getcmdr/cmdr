//! Which archive format a file is by its BYTES alone: the confirm for a name the
//! person ADDED (`cmdr_fs::archive_format::NameVerdict::Added`), which says "archive"
//! but no format.
//!
//! Every format with a signature is tried on the file's first
//! [`ARCHIVE_MAGIC_PREFIX_LEN`] bytes, the same magic predicates a built-in name's
//! confirm takes ([`crate::boundary`]). Brotli has no signature, so it can't be
//! found this way and isn't tried. A compression's magic is ambiguous between a
//! compressed tar and a single compressed file, so the start of the stream is
//! decoded and the tar's `ustar` magic looked for at offset 257. Some codecs only
//! emit output a whole block at a time (zstd, LZ4, bzip2), so the prefix grows in
//! bounded steps ([`DETECT_PREFIX_STEPS`]) until the decoder decides.
//!
//! No format means no route: the file stays a plain file. `DETAILS.md` § "Archive
//! extensions the person added".

use cmdr_fs::app_path::AppPath;
use cmdr_fs::rt::Runtime;
use cmdr_fs::volume::{Volume, VolumeError, VolumeReadStream};

use super::boundary::{
    ARCHIVE_MAGIC_PREFIX_LEN, RAR4_SIGNATURE, RAR5_SIGNATURE, XAR_SIGNATURE, bytes_match_compression_magic,
    bytes_start_with_zip_signature,
};
use super::read::{ArchiveFormat, DecodedHead, TarCodec, decode_head};
use cmdr_fs::archive_format::Compression;

/// How many leading bytes detection reads, step by step: one tar block, which every
/// signature fits in, then enough for a gzip, xz, or LZW stream's first output, then
/// a bzip2 block at its largest (`BZh9`: 900 kB in, a little more out of a
/// compressor). Past the last step a compression whose start decodes is called a
/// single compressed file, the reading that always opens. The cap is the self-
/// extracting probe's own (`SFX_SCAN_LIMIT`, 1 MiB).
pub(crate) const DETECT_PREFIX_STEPS: [usize; 3] = [ARCHIVE_MAGIC_PREFIX_LEN, 64 * 1024, 1024 * 1024];

/// The compressions detection tries, in the order their magic is checked. Brotli is
/// left out: it has no signature, so any file would have to be decoded to rule it out.
const DETECTABLE_COMPRESSIONS: [Compression; 6] = [
    Compression::Gzip,
    Compression::Bzip2,
    Compression::Xz,
    Compression::Zstd,
    Compression::Lz4,
    Compression::Lzw,
];

/// What one look at a file's first bytes decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sniffed {
    /// The bytes are this format.
    Format(ArchiveFormat),
    /// A compression's magic whose start didn't decode far enough to tell a tar from
    /// one compressed file: more bytes might. `fallback` is the answer when no more
    /// can be read.
    NeedMore {
        /// The single compressed file the stream is when nothing more decides.
        fallback: ArchiveFormat,
    },
    /// No archive format's bytes.
    NotAnArchive,
}

/// The format `prefix` (a file's first bytes) is, by every signature Cmdr reads.
/// `whole` says `prefix` is the whole file. Pure, bounded by `prefix`.
pub(crate) fn sniff_format(prefix: &[u8], whole: bool) -> Sniffed {
    if bytes_start_with_zip_signature(prefix) {
        return Sniffed::Format(ArchiveFormat::Zip);
    }
    if prefix.starts_with(RAR5_SIGNATURE) || prefix.starts_with(RAR4_SIGNATURE) {
        return Sniffed::Format(ArchiveFormat::Rar);
    }
    if prefix.starts_with(&[0x37, 0x7a, 0xbc, 0xaf, 0x27, 0x1c]) {
        return Sniffed::Format(ArchiveFormat::SevenZ);
    }
    if super::read::starts_a_cab_header(prefix) {
        return Sniffed::Format(ArchiveFormat::Cab);
    }
    if prefix.starts_with(XAR_SIGNATURE) {
        return Sniffed::Format(ArchiveFormat::Pkg);
    }
    if has_ustar_magic(prefix) {
        return Sniffed::Format(ArchiveFormat::Tar(TarCodec::Plain));
    }
    if let Some(compression) = DETECTABLE_COMPRESSIONS
        .into_iter()
        .find(|compression| bytes_match_compression_magic(*compression, prefix))
    {
        return sniff_compressed(compression, prefix, whole);
    }
    // Last: LHA's check is a heuristic on a method id at offset 2, the weakest one.
    if super::read::starts_an_lha_header(prefix) {
        return Sniffed::Format(ArchiveFormat::Lha);
    }
    Sniffed::NotAnArchive
}

/// A tar or a single compressed file, for a stream with `compression`'s magic: a tar
/// when its decoded start carries `ustar` at offset 257.
fn sniff_compressed(compression: Compression, prefix: &[u8], whole: bool) -> Sniffed {
    let single = ArchiveFormat::Compressed(compression);
    match decode_head(compression, prefix, whole, ARCHIVE_MAGIC_PREFIX_LEN) {
        DecodedHead::Decoded(head) if has_ustar_magic(&head) => {
            Sniffed::Format(ArchiveFormat::Tar(tar_codec(compression)))
        }
        // Decoded past the tar magic's offset, or to the stream's clean end.
        DecodedHead::Decoded(_) => Sniffed::Format(single),
        DecodedHead::RanDry => Sniffed::NeedMore { fallback: single },
        DecodedHead::Corrupt => Sniffed::NotAnArchive,
    }
}

/// The tar codec a tar wrapped in `compression` takes.
fn tar_codec(compression: Compression) -> TarCodec {
    match compression {
        Compression::Gzip => TarCodec::Gzip,
        Compression::Bzip2 => TarCodec::Bzip2,
        Compression::Xz => TarCodec::Xz,
        Compression::Zstd => TarCodec::Zstd,
        Compression::Lz4 => TarCodec::Lz4,
        Compression::Brotli => TarCodec::Brotli,
        Compression::Lzw => TarCodec::Lzw,
    }
}

/// Whether a tar block starts `bytes`: POSIX ustar and GNU tar both write `ustar` at 257.
fn has_ustar_magic(bytes: &[u8]) -> bool {
    matches!(bytes.get(257..262), Some(b"ustar"))
}

/// Detection over a file read by `read_prefix(len)` (its first `len` bytes, fewer at
/// its end), growing the prefix by [`DETECT_PREFIX_STEPS`]. `None` when the bytes are
/// no archive, or a read fails: an added name is confirmed by its bytes or not at all.
pub(crate) fn detect_format_with(
    mut read_prefix: impl FnMut(usize) -> std::io::Result<Vec<u8>>,
) -> Option<ArchiveFormat> {
    let mut ladder = Ladder::default();
    for step in DETECT_PREFIX_STEPS {
        if let Some(answer) = ladder.decide(&read_prefix(step).ok()?, step) {
            return answer;
        }
    }
    ladder.fallback
}

/// [`detect_format_with`] for a file on `volume`, read through the volume's own I/O:
/// a positioned read where it has one, else the start of ONE read stream (an entry of
/// another archive, which has no positioned reads), grown in place.
///
/// A remote read costs a round trip, so this takes two steps, not three: the first
/// block, then, only when that can't decide, one read at the cap. The sniff decodes
/// (up to a bzip2 block's worth), so it runs on `runtime`'s blocking pool, ❌ never on
/// the async executor.
pub(crate) async fn detect_format_on(volume: &dyn Volume, path: &AppPath, runtime: &Runtime) -> Option<ArchiveFormat> {
    let mut source = PrefixSource::Ranged;
    let mut ladder = Ladder::default();
    for step in [
        ARCHIVE_MAGIC_PREFIX_LEN,
        DETECT_PREFIX_STEPS[DETECT_PREFIX_STEPS.len() - 1],
    ] {
        let prefix = source.up_to(volume, path, step).await.ok()?;
        let (answer, back) = runtime
            .spawn_blocking(move || {
                let mut ladder = ladder;
                let answer = ladder.decide(&prefix, step);
                (answer, ladder)
            })
            .await
            .ok()?;
        if let Some(answer) = answer {
            return answer;
        }
        ladder = back;
    }
    ladder.fallback
}

/// Where [`detect_format_on`] reads a file's first bytes from.
enum PrefixSource {
    /// By position (`Volume::read_range`): each step reads from offset 0 again.
    Ranged,
    /// One read stream, for a volume with no positioned reads: what it has read so
    /// far, and whether it ended.
    Stream {
        stream: Box<dyn VolumeReadStream>,
        read: Vec<u8>,
        ended: bool,
    },
}

impl PrefixSource {
    /// Up to `len` bytes from the start of `path` on `volume`, fewer only at its end.
    async fn up_to(&mut self, volume: &dyn Volume, path: &AppPath, len: usize) -> Result<Vec<u8>, VolumeError> {
        if let PrefixSource::Ranged = self {
            match volume.read_range(path, 0, len).await {
                Err(VolumeError::NotSupported) => {
                    *self = PrefixSource::Stream {
                        stream: volume.open_read_stream(path).await?,
                        read: Vec::new(),
                        ended: false,
                    };
                }
                read => return read,
            }
        }
        let PrefixSource::Stream { stream, read, ended } = self else {
            return Ok(Vec::new());
        };
        while read.len() < len && !*ended {
            match stream.next_chunk().await {
                Some(chunk) => read.extend(chunk?),
                None => *ended = true,
            }
        }
        Ok(read[..read.len().min(len)].to_vec())
    }
}

/// One climb up [`DETECT_PREFIX_STEPS`]: what the last step left undecided.
// DEFAULT-OK: nothing undecided yet before the first step.
#[derive(Default)]
struct Ladder {
    fallback: Option<ArchiveFormat>,
}

impl Ladder {
    /// The answer `prefix`, read asking for `step` bytes, gives (`Some`), or `None` to
    /// read the next step.
    fn decide(&mut self, prefix: &[u8], step: usize) -> Option<Option<ArchiveFormat>> {
        let whole = prefix.len() < step;
        match sniff_format(prefix, whole) {
            Sniffed::Format(format) => Some(Some(format)),
            Sniffed::NotAnArchive => Some(None),
            Sniffed::NeedMore { fallback } if whole => Some(Some(fallback)),
            Sniffed::NeedMore { fallback } => {
                self.fallback = Some(fallback);
                None
            }
        }
    }
}

#[cfg(test)]
#[path = "detect_test.rs"]
mod tests;
