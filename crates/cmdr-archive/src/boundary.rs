//! Archive-boundary detection: does a path cross into a supported archive?
//!
//! The transparent-path model presents a `.zip` as a folder: navigating to
//! `/path/to/foo.zip/inner` should route to the read-only `ArchiveVolume` for
//! `foo.zip` and list `inner` inside it. This module owns the ONE detector both
//! `VolumeManager::resolve` and `commands/volumes.rs` share, so the pane label
//! and the I/O target can never disagree (two drifting detectors is the failure
//! this centralizes away).
//!
//! Two tiers, by cost:
//!
//! - [`archive_boundary_candidate`] / [`has_supported_archive_extension`] are
//!   pure string checks (no I/O), both in `cmdr_fs::archive_format`. Extension-only is deliberate: it's what
//!   `FileEntry.is_archive` uses at listing time, where a magic-byte sniff per
//!   entry would be a round-trip-per-file on a remote backend (principles 3/5).
//! - [`confirm_archive_boundary`] adds the I/O the string check can't do: it
//!   confirms the candidate component is a real FILE (a directory literally
//!   named `foo.zip` must lose to normal directory navigation) and that its
//!   first bytes are a zip signature (a mislabeled file isn't routed). This runs
//!   once per navigation, only when a component carries an archive extension.
//!   It's `std::fs`-only; the parent-aware confirm a host routes with (local or
//!   through a remote parent's own I/O) is `crate::boundary_on_parent`'s.

use std::path::{Path, PathBuf};

use cmdr_fs::app_path::{AppPath, AppPathBuf, NativeRefusal, PathArithmetic, RelativeAppPathBuf};
use cmdr_fs::archive_format::Compression;
use cmdr_fs::log_private::LogPrivate;

use super::read::{ArchiveFormat, TarCodec, format_for_name, format_for_path};

/// Longest header prefix any format's magic check needs. A plain `.tar`'s ustar
/// magic sits at offset 257, so one 512-byte tar block covers every format
/// (every other magic lives at offset 0, and brotli, which has none, decodes it).
pub(crate) const ARCHIVE_MAGIC_PREFIX_LEN: usize = 512;

// The extension predicate and the extension-only split live in
// `cmdr_fs::archive_format` alongside `format_for_name`, the suffix table both
// delegate to: `FileEntry::new` sets `is_archive` from the predicate, and the
// listing engine asks the split without depending on this crate. The predicate is
// re-exported so this module stays its import site; the split is named at
// `cmdr_fs::archive_format` everywhere.
pub use cmdr_fs::archive_format::has_supported_archive_extension;
use cmdr_fs::archive_format::{archive_boundary_candidate, archive_boundary_candidate_at};

/// The RAR 5 signature (technote § "RAR 5.0 signature").
pub(crate) const RAR5_SIGNATURE: &[u8] = &[0x52, 0x61, 0x72, 0x21, 0x1a, 0x07, 0x01, 0x00];
/// The RAR 4 (1.5–4.x) signature.
pub(crate) const RAR4_SIGNATURE: &[u8] = &[0x52, 0x61, 0x72, 0x21, 0x1a, 0x07, 0x00];

/// Whether `header` (a file's first bytes, ideally [`ARCHIVE_MAGIC_PREFIX_LEN`]
/// long) carries the magic signature for `format`. Short slices simply fail to
/// match (never panic), so a truncated read declines the route rather than
/// mis-detecting. Shared by the local sniff and the REMOTE confirm
/// (`crate::boundary_on_parent`), so both agree on what "is a `<format>`" means.
pub(crate) fn bytes_match_archive_magic(format: ArchiveFormat, header: &[u8]) -> bool {
    match format {
        // A document container carries the same `PK\x03\x04` header, so the
        // magic confirm is the zip one; only writability differs.
        ArchiveFormat::Zip | ArchiveFormat::Ooxml => bytes_start_with_zip_signature(header),
        // A plain tar has no signature at offset 0; the ustar magic sits at 257.
        // (A pre-POSIX v7 tar has none at all — those are accepted by extension +
        // a successful parse rather than magic, but modern tars are ustar/GNU/pax.)
        ArchiveFormat::Tar(TarCodec::Plain) => matches!(header.get(257..262), Some(b"ustar")),
        // A compressed tar is confirmed as its outer stream, the same check a
        // single file with that compression takes (a `.taz`: either of its two).
        ArchiveFormat::Tar(codec) => codec
            .compressions()
            .iter()
            .any(|compression| bytes_match_compression_magic(*compression, header)),
        ArchiveFormat::SevenZ => header.starts_with(&[0x37, 0x7a, 0xbc, 0xaf, 0x27, 0x1c]),
        // A member header's method id (`-lh5-`) at offset 2, with its level's
        // size field plausible. A self-extracting `.exe` LZH isn't routed.
        ArchiveFormat::Lha => super::read::starts_an_lha_header(header),
        // `MSCF`, the zero field after it, and major version 1. A
        // self-extracting `.exe` cabinet isn't routed.
        ArchiveFormat::Cab => super::read::starts_a_cab_header(header),
        ArchiveFormat::Compressed(compression) => bytes_match_compression_magic(compression, header),
        // RAR 5 (`Rar!\x1a\x07\x01\x00`) or RAR 4 (`Rar!\x1a\x07\x00`). RAR 1.4's
        // `RE~^` is deliberately absent: nothing here reads it.
        ArchiveFormat::Rar => header.starts_with(RAR5_SIGNATURE) || header.starts_with(RAR4_SIGNATURE),
    }
}

/// Whether `header` starts a `compression` stream: the signature at offset 0, or
/// for brotli, which has none, a prefix that decodes. Also what picks a `.taz`'s
/// decoder (`read::format::open_tar_decoder`), so the two can't disagree.
pub(crate) fn bytes_match_compression_magic(compression: Compression, header: &[u8]) -> bool {
    match compression {
        Compression::Gzip => header.starts_with(&[0x1f, 0x8b]),
        Compression::Bzip2 => header.starts_with(b"BZh"),
        Compression::Xz => header.starts_with(&[0xfd, b'7', b'z', b'X', b'Z', 0x00]),
        Compression::Zstd => header.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]),
        // The LZ4 FRAME format; the legacy `lz4 -l` format isn't decoded.
        Compression::Lz4 => header.starts_with(&[0x04, 0x22, 0x4d, 0x18]),
        Compression::Lzw => header.starts_with(&[0x1f, 0x9d]),
        Compression::Brotli => brotli_prefix_decodes(header),
    }
}

/// How much output the brotli confirm decodes before it calls the prefix good: a
/// few hundred header bytes can expand a long way, and the first 64 KiB of valid
/// output is proof enough.
const BROTLI_CONFIRM_OUTPUT: usize = 64 * 1024;

/// The brotli "magic": a brotli stream has no signature, so the confirm decodes
/// `header` and accepts it unless the decoder rejects the bytes as invalid. A
/// prefix that just runs out is fine (the rest of the file follows it); an empty
/// one names nothing. A random file mislabeled `.br` almost always fails within
/// its first few bytes (a bad window size or Huffman code).
fn brotli_prefix_decodes(header: &[u8]) -> bool {
    use brotli_decompressor::{BrotliDecompressStream, BrotliResult, BrotliState, StandardAlloc};
    if header.is_empty() {
        return false;
    }
    let mut state = BrotliState::new(
        StandardAlloc::default(),
        StandardAlloc::default(),
        StandardAlloc::default(),
    );
    let mut output = vec![0u8; 4096];
    let (mut avail_in, mut input_offset, mut total_out) = (header.len(), 0usize, 0usize);
    loop {
        let (mut avail_out, mut output_offset) = (output.len(), 0usize);
        let result = BrotliDecompressStream(
            &mut avail_in,
            &mut input_offset,
            header,
            &mut avail_out,
            &mut output_offset,
            &mut output,
            &mut total_out,
            &mut state,
        );
        match result {
            BrotliResult::ResultFailure => return false,
            BrotliResult::NeedsMoreInput | BrotliResult::ResultSuccess => return true,
            BrotliResult::NeedsMoreOutput if total_out >= BROTLI_CONFIRM_OUTPUT => return true,
            BrotliResult::NeedsMoreOutput => {}
        }
    }
}

/// The I/O-backed boundary check used at navigation / resolve time.
///
/// Runs [`archive_boundary_candidate`], then confirms the candidate is a real
/// archive: (a) the component is a FILE — a directory literally named `foo.zip`
/// must lose to normal directory navigation — and (b) its bytes carry the
/// format's magic ([`bytes_match_archive_magic`]), so a mislabeled non-archive
/// isn't routed. Returns the split only when both hold. A cloud-only file, and
/// one whose first bytes can't be read, go by their name ([`sniff_verdict`]).
///
/// Blocking (a local stat + a few-byte read). Callers on the async executor
/// accept it because it runs once per navigation and only when a path component
/// carries an archive extension (the pure candidate check gates the I/O).
/// This is `std::fs`-only, so it answers for a LOCAL parent alone; a host asks
/// `confirm_archive_boundary_on_parent`, which forks to a remote parent's own
/// I/O (sharing this module's magic predicate).
pub(crate) fn confirm_archive_boundary(path: &Path) -> Option<(PathBuf, PathBuf)> {
    let (archive_path, inner_path) = archive_boundary_candidate(path)?;
    let metadata = std::fs::metadata(&archive_path).ok()?;
    if !metadata.is_file() {
        return None;
    }
    let format = format_for_path(&archive_path)?;
    if !file_matches_archive_magic(&archive_path, format) {
        return None;
    }
    Some((archive_path, inner_path))
}

/// Whether `path` crosses into a confirmed supported archive — the `.zip` file
/// ITSELF (empty inner) OR a path inside it. This is the "enter the archive"
/// predicate: navigation and listing route the `.zip` path here to browse the
/// archive root.
///
/// For write/copy/viewer sites that operate ON a path, prefer
/// [`path_is_inside_archive`]: those must treat the `.zip` file itself as a
/// normal file (copy/move/rename/view it), and only refuse or route paths
/// genuinely INSIDE the archive.
pub fn path_crosses_archive_boundary(path: &Path) -> bool {
    confirm_archive_boundary(path).is_some()
}

/// Whether `path` points at something INSIDE a confirmed archive (a non-empty
/// inner path like `foo.zip/entry`), as opposed to the `.zip` file itself.
///
/// This is the predicate for sites that operate ON a path rather than navigate
/// INTO it: copy/move/delete/rename guards, source routing, drag locality, and
/// the viewer. The `.zip` file itself is a regular file — copying, moving,
/// renaming, or viewing it must behave exactly like any other file — so those
/// sites must NOT treat it as archive-internal. Only a genuinely-inner path is
/// read-only / extract-routed / non-materializable.
pub fn path_is_inside_archive(path: &Path) -> bool {
    confirm_archive_boundary(path).is_some_and(|(_zip, inner)| !inner.as_os_str().is_empty())
}

/// True when a path targets an archive FILE Cmdr tried to browse — the archive
/// component exists and is a regular file (not a directory that merely shares the
/// name). Path + a cheap stat, no magic check: the caller pairs it with the
/// listing error kind to decide whether a FAILED listing was a damaged/mislabeled
/// archive (`NotSupported`/`IoError`) versus a valid archive with a missing inner
/// path (`NotFound`). A real directory named `foo.zip` returns false — it lists
/// like any folder.
pub fn path_targets_archive_file(path: &Path) -> bool {
    let Some((archive_path, _inner)) = archive_boundary_candidate(path) else {
        return false;
    };
    std::fs::metadata(&archive_path).is_ok_and(|meta| meta.is_file())
}

/// The archive format `path`'s last name denotes, read as its native text, as
/// [`format_for_path`] reads a native one.
pub(crate) fn format_at(path: &AppPath) -> Option<ArchiveFormat> {
    format_for_name(&path.file_name()?.native_text()?)
}

/// [`confirm_archive_boundary`] for an app path: the split when `path` crosses
/// into a confirmed archive on this machine's disk. The archive file crosses to
/// the OS at [`AppPath::to_native`]; a path the OS can't open (a scheme path) is
/// no archive here.
pub fn confirm_archive_boundary_at(path: &AppPath) -> Option<(AppPathBuf, RelativeAppPathBuf)> {
    let (archive, inner) = archive_boundary_candidate_at(path)?;
    confirms_on_disk(&archive).then_some((archive, inner))
}

/// Whether the archive at `archive` is a real file on this machine's disk
/// carrying its format's magic.
pub(crate) fn confirms_on_disk(archive: &AppPath) -> bool {
    let Ok(native) = native_of(archive) else {
        return false;
    };
    if !std::fs::metadata(&native).is_ok_and(|meta| meta.is_file()) {
        return false;
    }
    format_at(archive).is_some_and(|format| file_matches_archive_magic(&native, format))
}

/// Where the local backing file of an archive at `path` lives on this machine:
/// [`AppPath::to_native`], the one crossing. A browser build has no local files,
/// so every path there is `NotLocal`.
pub(crate) fn native_of(path: &AppPath) -> Result<PathBuf, NativeRefusal> {
    #[cfg(not(target_family = "wasm"))]
    return path.to_native();
    #[cfg(target_family = "wasm")]
    {
        let _ = path;
        Err(NativeRefusal::NotLocal)
    }
}

/// [`path_crosses_archive_boundary`] for an app path.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "a typed twin the host switches to when its routing speaks app paths"
    )
)]
pub(crate) fn path_crosses_archive_boundary_at(path: &AppPath) -> bool {
    confirm_archive_boundary_at(path).is_some()
}

/// [`path_is_inside_archive`] for an app path.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "a typed twin the host switches to when its routing speaks app paths"
    )
)]
pub(crate) fn path_is_inside_archive_at(path: &AppPath) -> bool {
    confirm_archive_boundary_at(path).is_some_and(|(_archive, inner)| !inner.is_empty())
}

/// [`path_targets_archive_file`] for an app path.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "a typed twin the host switches to when its routing speaks app paths"
    )
)]
pub(crate) fn path_targets_archive_file_at(path: &AppPath) -> bool {
    let Some((archive, _inner)) = archive_boundary_candidate_at(path) else {
        return false;
    };
    native_of(&archive).is_ok_and(|native| std::fs::metadata(native).is_ok_and(|meta| meta.is_file()))
}

/// Whether the local file at `path` is a `format` archive by its first bytes
/// ([`bytes_match_archive_magic`]), as [`sniff_verdict`] rules.
fn file_matches_archive_magic(path: &Path, format: ArchiveFormat) -> bool {
    let online_only = cmdr_fs::cloud_files::is_online_only_at(path);
    sniff_verdict(format, online_only, || read_magic_prefix(path), path)
}

/// Reads up to [`ARCHIVE_MAGIC_PREFIX_LEN`] bytes from the start of `path`. A
/// file shorter than the prefix (a tiny zip) yields fewer bytes, which the magic
/// check tolerates.
fn read_magic_prefix(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut buf = vec![0u8; ARCHIVE_MAGIC_PREFIX_LEN];
    let mut filled = 0;
    while filled < buf.len() {
        match file.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err),
        }
    }
    buf.truncate(filled);
    Ok(buf)
}

/// The sniff's rule, apart from the disk: whether a local file whose name says
/// `format` is confirmed as one.
///
/// - **A cloud-only file is confirmed by its name, unread** (`online_only`). Reading
///   its first bytes would make the provider download the whole file just to
///   check four of them, so the archive's own load, which the person asked for,
///   does the download instead (getcmdr/cmdr#1934).
/// - **Bytes that were read decide**: they match the format's magic or they
///   don't, and an empty file doesn't.
/// - **A read that failed is not "not an archive"**: the name says archive, so
///   it's confirmed, and the load meets the same fault and reports it typed with
///   its errno. Calling it "not an archive" sent the path to the parent volume,
///   which listed a file as a folder and answered `ENOTDIR`, shown as a damaged
///   archive (getcmdr/cmdr#1934: a OneDrive file's first read fails fast).
fn sniff_verdict(
    format: ArchiveFormat,
    online_only: bool,
    read: impl FnOnce() -> std::io::Result<Vec<u8>>,
    path: &Path,
) -> bool {
    if online_only {
        return true;
    }
    match read() {
        Ok(bytes) => bytes_match_archive_magic(format, &bytes),
        Err(err) => {
            log::warn!(
                target: "archive",
                "Couldn't read the start of {} to check it's an archive, so its name decides: {err} (errno {:?})",
                LogPrivate::file_path(path),
                err.raw_os_error()
            );
            true
        }
    }
}

/// Whether `bytes` (a file's first four bytes) match one of the three zip
/// start-of-file signatures: a local file header (`PK\x03\x04`), an empty
/// archive's end-of-central-directory (`PK\x05\x06`), or the spanned-archive
/// marker (`PK\x07\x08`). Fewer than four bytes isn't a zip.
///
/// The zip arm of [`bytes_match_archive_magic`], which both the local sniff and
/// the remote confirm go through.
fn bytes_start_with_zip_signature(bytes: &[u8]) -> bool {
    matches!(
        bytes.get(..4),
        Some(b"PK\x03\x04") | Some(b"PK\x05\x06") | Some(b"PK\x07\x08")
    )
}

#[cfg(test)]
#[path = "boundary_test.rs"]
mod tests;
