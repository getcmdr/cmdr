//! Which archive format a filename denotes.
//!
//! Format is decided by filename SUFFIX (extension-only, no I/O), and this is
//! the single source of truth for it. `FileEntry.is_archive` uses
//! [`has_supported_archive_extension`] at listing time, where a magic-byte sniff
//! per entry would be a round-trip-per-file on a remote backend; the app's
//! boundary detector confirms with magic bytes once, at navigation time.
//!
//! [`archive_boundary_candidate`] is the same suffix test applied to each component
//! of a path: where an archive path splits into the archive and the path inside
//! it, still with no I/O. It lives here, not beside `cmdr-archive`'s magic-byte
//! confirm, so the listing engine can ask it without depending on every codec;
//! [`archive_boundary_candidate_at`] is its app-path twin, here for the same reason
//! (the browser demo asks it too).
//!
//! Only the naming lives here. The decoders that unwrap a compressed tar or a
//! single compressed file are the app's, next to the rest of the archive reading core.

use std::borrow::Cow;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::app_path::{AppPath, AppPathBuf, PathArithmetic, RelativeAppPathBuf, is_escape, unescape_bytes};

/// The archive formats Cmdr browses as folders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveFormat {
    /// A zip archive (the first-class, read+write format).
    Zip,
    /// A zip-container DOCUMENT or app package: `.docx` / `.xlsx` / `.pptx` /
    /// `.jar` / `.apk`. Byte-identical to [`Zip`](Self::Zip) on the read side, and
    /// deliberately its own variant on the WRITE side: `ensure_zip_writable`
    /// admits `Zip` alone, so a document can't be mutated through the
    /// archive-edit flow no matter which route reaches it. That's the whole point
    /// of the variant — a user must never corrupt a Word file by wandering into
    /// it — so ❌ never fold this back into `Zip` or add it to that guard.
    Ooxml,
    /// A tar archive, possibly wrapped in one whole-file compression stream.
    Tar(TarCodec),
    /// A 7z archive (read-only).
    SevenZ,
    /// An LZH / LHA archive (`.lzh`, `.lha`; read-only). Each member's header
    /// sits right before its data and records the data's length, so the index
    /// hops header to header and a member reads on its own: random-access, like
    /// a zip.
    Lha,
    /// A Windows cabinet file (`.cab`; read-only). Its files share their FOLDER's
    /// one compressed stream (MSZIP, LZX, or Quantum carry state across it), so
    /// reading a file decodes its folder from the start: sequential, like a solid
    /// 7z.
    Cab,
    /// ONE file wrapped in one compression stream (`notes.txt.gz`), shown the way
    /// 7-Zip and Total Commander show it: a read-only folder holding the single
    /// decompressed file. Sequential, like a compressed tar.
    Compressed(Compression),
}

/// The outer compression wrapping a tar's byte stream. `Plain` is an
/// uncompressed `.tar` (random-access members); the rest wrap the whole tar in
/// one sequential stream (no random access — the archive reading core's
/// `index` module explains the sequential class).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TarCodec {
    /// An uncompressed `.tar`: members are randomly accessible.
    Plain,
    /// `.tar.gz` / `.tgz`.
    Gzip,
    /// `.tar.bz2` / `.tbz2` / `.tbz`.
    Bzip2,
    /// `.tar.xz` / `.txz`.
    Xz,
    /// `.tar.zst` / `.tzst`.
    Zstd,
    /// `.tar.lz4` / `.tlz4` (the LZ4 frame format).
    Lz4,
    /// `.tar.br` / `.tbr`.
    Brotli,
    /// `.tar.Z` / `.tZ` (Unix `compress`).
    Lzw,
}

impl TarCodec {
    /// The whole-stream compression this tar is wrapped in, `None` for a plain
    /// `.tar`. One decoder set serves both a compressed tar and a single
    /// compressed file.
    pub const fn compression(self) -> Option<Compression> {
        match self {
            TarCodec::Plain => None,
            TarCodec::Gzip => Some(Compression::Gzip),
            TarCodec::Bzip2 => Some(Compression::Bzip2),
            TarCodec::Xz => Some(Compression::Xz),
            TarCodec::Zstd => Some(Compression::Zstd),
            TarCodec::Lz4 => Some(Compression::Lz4),
            TarCodec::Brotli => Some(Compression::Brotli),
            TarCodec::Lzw => Some(Compression::Lzw),
        }
    }
}

/// A whole-stream compression format: what wraps a compressed tar, and what a
/// single compressed file ([`ArchiveFormat::Compressed`]) is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compression {
    /// gzip (`.gz`): deflate in one or more concatenated members.
    Gzip,
    /// bzip2 (`.bz2`).
    Bzip2,
    /// xz (`.xz`): LZMA2 in one or more concatenated streams.
    Xz,
    /// Zstandard (`.zst`).
    Zstd,
    /// The LZ4 frame format (`.lz4`).
    Lz4,
    /// Brotli (`.br`): a raw stream with no header or signature.
    Brotli,
    /// Unix `compress` (`.Z`): LZW.
    Lzw,
}

impl ArchiveFormat {
    /// The format as a person (or a model) names it: `zip`, `tar`, `tar.gz`,
    /// `tar.bz2`, `tar.xz`, `tar.zst`, `tar.lz4`, `tar.br`, `tar.Z`, `7z`, `lzh`, `cab`, and for a
    /// single compressed file `gz`,
    /// `bz2`, `xz`, `zst`, `lz4`, `br`, `Z`. The canonical suffix without its dot,
    /// so it round-trips through [`format_for_name`].
    ///
    /// [`Ooxml`](Self::Ooxml) is the one exception, and can't be otherwise: it
    /// covers five suffixes, so no single label round-trips to it. It answers
    /// `zip` — the container it genuinely is, and the honest word for a reader
    /// asking what a `.docx` is made of.
    pub fn label(self) -> &'static str {
        match self {
            ArchiveFormat::Zip | ArchiveFormat::Ooxml => "zip",
            ArchiveFormat::Tar(TarCodec::Plain) => "tar",
            ArchiveFormat::Tar(TarCodec::Gzip) => "tar.gz",
            ArchiveFormat::Tar(TarCodec::Bzip2) => "tar.bz2",
            ArchiveFormat::Tar(TarCodec::Xz) => "tar.xz",
            ArchiveFormat::Tar(TarCodec::Zstd) => "tar.zst",
            ArchiveFormat::Tar(TarCodec::Lz4) => "tar.lz4",
            ArchiveFormat::Tar(TarCodec::Brotli) => "tar.br",
            ArchiveFormat::Tar(TarCodec::Lzw) => "tar.Z",
            ArchiveFormat::SevenZ => "7z",
            ArchiveFormat::Lha => "lzh",
            ArchiveFormat::Cab => "cab",
            ArchiveFormat::Compressed(Compression::Gzip) => "gz",
            ArchiveFormat::Compressed(Compression::Bzip2) => "bz2",
            ArchiveFormat::Compressed(Compression::Xz) => "xz",
            ArchiveFormat::Compressed(Compression::Zstd) => "zst",
            ArchiveFormat::Compressed(Compression::Lz4) => "lz4",
            ArchiveFormat::Compressed(Compression::Brotli) => "br",
            ArchiveFormat::Compressed(Compression::Lzw) => "Z",
        }
    }

    /// Whether extracting from this format is inherently SEQUENTIAL: the whole
    /// stream (or a solid block) must be decoded front-to-back, so there's no
    /// cheap random access to an arbitrary entry. A plain `.tar` and a `.zip` are
    /// random-access, and so is an LZH; a compressed tar, 7z, a cabinet, and a
    /// single compressed file are sequential.
    ///
    /// Drives the copy planner's one-pass strategy (the O(n²) trap: a per-entry
    /// random read of a sequential archive re-decodes the prefix every time).
    pub fn is_sequential(self) -> bool {
        match self {
            // A document container is a zip: random-access, same as one.
            ArchiveFormat::Zip | ArchiveFormat::Ooxml => false,
            ArchiveFormat::Tar(TarCodec::Plain) => false,
            ArchiveFormat::Tar(_) => true,
            ArchiveFormat::SevenZ => true,
            // Every member's header records where its data ends, so the index
            // seeks past what it doesn't need and a member decodes on its own.
            ArchiveFormat::Lha => false,
            // A cabinet's files share their folder's compressed stream, which
            // carries the decoder's state from its first block to its last.
            ArchiveFormat::Cab => true,
            ArchiveFormat::Compressed(_) => true,
        }
    }

    /// How this format stores entry names, which picks the escape alphabet a path inside
    /// it takes: 7z writes UTF-16, zip and tar raw bytes (UTF-8 or a legacy code page),
    /// and a single compressed file names its one entry from bytes too (the outer name or
    /// gzip's header). What an archive volume answers for `Volume::namer`.
    pub const fn namer(self) -> crate::app_path::Namer {
        match self {
            ArchiveFormat::Zip
            | ArchiveFormat::Ooxml
            | ArchiveFormat::Tar(_)
            | ArchiveFormat::Lha
            | ArchiveFormat::Cab
            | ArchiveFormat::Compressed(_) => crate::app_path::Namer::Bytes,
            ArchiveFormat::SevenZ => crate::app_path::Namer::Units,
        }
    }
}

/// The archive format a file NAME denotes, or `None` if it isn't a browsable
/// archive. Suffix-only, case-insensitive, no I/O.
///
/// Longest suffix wins, so `foo.tar.gz` is a gzip-compressed tar, not a plain
/// `.tar` (which its `.tar` substring would suggest) nor a single compressed
/// file named `foo.tar`. A bare `.gz` (and every other single-file suffix) is an
/// [`ArchiveFormat::Compressed`]: a folder holding the one decompressed file.
pub fn format_for_name(name: &str) -> Option<ArchiveFormat> {
    matching_suffix(name).map(|(_, format)| format)
}

/// What a single compressed file decompresses to by name: `name` minus its
/// compression suffix (`notes.txt.gz` → `notes.txt`), as `gunzip` names its
/// output. `None` unless `name` denotes an [`ArchiveFormat::Compressed`].
pub fn decompressed_name(name: &str) -> Option<&str> {
    match matching_suffix(name)? {
        // Every suffix is ASCII, so cutting its byte length off the end lands on
        // a char boundary.
        (len, ArchiveFormat::Compressed(_)) => name.get(..name.len() - len),
        _ => None,
    }
}

/// The suffix entry `name` matches, as its byte length and its format.
/// Case-insensitive, and the suffix must be preceded by a real stem (a
/// leading-dot dotfile like `.tar` is not an archive), matching
/// `Path::extension`'s "needs a stem" rule.
fn matching_suffix(name: &str) -> Option<(usize, ArchiveFormat)> {
    let lower = name.to_ascii_lowercase();
    // Ordered longest-first so `.tar.gz` matches before `.tar` or `.gz`. The FE
    // mirror's test parses this table, so keep its `(".suffix", …)` shape.
    const SUFFIXES: &[(&str, ArchiveFormat)] = &[
        (".tar.gz", ArchiveFormat::Tar(TarCodec::Gzip)),
        (".tar.bz2", ArchiveFormat::Tar(TarCodec::Bzip2)),
        (".tar.xz", ArchiveFormat::Tar(TarCodec::Xz)),
        (".tar.zst", ArchiveFormat::Tar(TarCodec::Zstd)),
        (".tar.lz4", ArchiveFormat::Tar(TarCodec::Lz4)),
        (".tar.br", ArchiveFormat::Tar(TarCodec::Brotli)),
        (".tar.z", ArchiveFormat::Tar(TarCodec::Lzw)),
        // The short aliases bsdtar (libarchive) or 7-Zip (`.tlz4` and `.tbr`
        // from the 7-Zip-zstd fork) recognize. `.tz` is libarchive's `.tZ`. ❌ No
        // `.taz`: libarchive reads it as gzip, 7-Zip as `compress`.
        (".tgz", ArchiveFormat::Tar(TarCodec::Gzip)),
        (".tbz2", ArchiveFormat::Tar(TarCodec::Bzip2)),
        (".tbz", ArchiveFormat::Tar(TarCodec::Bzip2)),
        (".txz", ArchiveFormat::Tar(TarCodec::Xz)),
        (".tzst", ArchiveFormat::Tar(TarCodec::Zstd)),
        (".tlz4", ArchiveFormat::Tar(TarCodec::Lz4)),
        (".tbr", ArchiveFormat::Tar(TarCodec::Brotli)),
        (".tz", ArchiveFormat::Tar(TarCodec::Lzw)),
        (".tar", ArchiveFormat::Tar(TarCodec::Plain)),
        (".zip", ArchiveFormat::Zip),
        (".7z", ArchiveFormat::SevenZ),
        (".lzh", ArchiveFormat::Lha),
        (".lha", ArchiveFormat::Lha),
        (".cab", ArchiveFormat::Cab),
        // Zip containers that are a DOCUMENT or an app package, not an archive
        // the user assembled. Browsable (they really are zips), never writable.
        (".docx", ArchiveFormat::Ooxml),
        (".xlsx", ArchiveFormat::Ooxml),
        (".pptx", ArchiveFormat::Ooxml),
        (".jar", ArchiveFormat::Ooxml),
        (".apk", ArchiveFormat::Ooxml),
        // A single compressed file: a one-file folder. After every tar alias, so
        // `.tar.gz` stays a tar. `.z` is `.Z` lowercased (Unix `compress`).
        (".bz2", ArchiveFormat::Compressed(Compression::Bzip2)),
        (".zst", ArchiveFormat::Compressed(Compression::Zstd)),
        (".lz4", ArchiveFormat::Compressed(Compression::Lz4)),
        (".gz", ArchiveFormat::Compressed(Compression::Gzip)),
        (".xz", ArchiveFormat::Compressed(Compression::Xz)),
        (".br", ArchiveFormat::Compressed(Compression::Brotli)),
        (".z", ArchiveFormat::Compressed(Compression::Lzw)),
    ];
    SUFFIXES
        .iter()
        .find(|(suffix, _)| lower.ends_with(suffix) && lower.len() > suffix.len())
        .map(|(suffix, format)| (suffix.len(), *format))
}

/// The archive format the last component of `path` denotes (see
/// [`format_for_name`]).
pub fn format_for_path(path: &Path) -> Option<ArchiveFormat> {
    path.file_name().and_then(|n| n.to_str()).and_then(format_for_name)
}

/// Whether `name` ends in a browsable-archive extension. A pure string check, no
/// I/O: it's what `FileEntry::new` sets `is_archive` from, for every entry of
/// every listing.
pub fn has_supported_archive_extension(name: &str) -> bool {
    format_for_name(name).is_some()
}

/// The extension-only boundary candidate (no I/O). If a path component (scanning
/// from the root) carries a supported archive extension, split there: return
/// `(archive_path, inner_path)` where `archive_path` is the path up to and
/// including the FIRST such component and `inner_path` is the remainder (empty
/// when the archive component is the last one).
///
/// Leftmost match wins, so a nested `a.zip/b.zip/…` routes into `a.zip` and
/// treats `b.zip` as a plain inner entry — nested archives are out of scope
/// (an inner archive is a file, not a recursively-browsable volume).
///
/// This only looks at the path string; it does NOT confirm the component is a
/// real archive file. `cmdr_archive::confirm_archive_boundary` confirms it at
/// navigation time.
///
/// ❗ **The archive path is SLICED out of the input, never rebuilt from its
/// components**, so it comes back spelled exactly as the caller wrote it. A
/// remote volume addresses its files as `<scheme>://<authority>/…`, which is a
/// RELATIVE path in `Path`'s terms (`sftp:` is just a component), so pushing the
/// components into a fresh `PathBuf` collapses the `//` into `sftp:/…`. Every
/// inner entry's path joins under this one, so that one lost slash reaches the
/// frontend, where it stops being a path parent arithmetic can run on: Backspace
/// inside a remote archive went dead and `..` landed on the volume root
/// (ERR-J2U6A). `Path`'s `Eq` is a component compare and reads the two spellings
/// as equal, so ❌ a `PathBuf` assertion can't defend this; compare strings.
pub fn archive_boundary_candidate(path: &Path) -> Option<(PathBuf, PathBuf)> {
    archive_boundary_candidates(path).next()
}

/// Every archive-named component in `path`, left to right, each split as
/// [`archive_boundary_candidate`] splits the first: the archive path SLICED out
/// of the input, and the inner path after it. For a router that has to find the
/// archive inside another route's namespace (a `.zip` in a restic snapshot), where
/// an archive-named folder further left isn't the one it's after.
pub fn archive_boundary_candidates(path: &Path) -> impl Iterator<Item = (PathBuf, PathBuf)> + '_ {
    // Byte-wise, because a path component is only required to be UTF-8 where the
    // extension check reads it: `to_str()` on the whole path would decline a
    // valid archive under a non-UTF-8 ancestor directory.
    let bytes = path.as_os_str().as_encoded_bytes();
    let mut start = Some(0);
    std::iter::from_fn(move || {
        loop {
            let from = start?;
            let end = bytes[from..]
                .iter()
                .position(|byte| *byte == b'/')
                .map_or(bytes.len(), |offset| from + offset);
            start = (end < bytes.len()).then_some(end + 1);
            if std::str::from_utf8(&bytes[from..end])
                .ok()
                .is_some_and(has_supported_archive_extension)
            {
                // Everything past the separator is the inner path, empty when the
                // archive component is the last one.
                let inner_start = bytes.len().min(end + 1);
                // SAFETY: both halves are cut from one `OsStr`'s encoded bytes right
                // before or after an ASCII `/`, which std documents as a valid split
                // point, so each half is valid encoded bytes of the same encoding.
                let (archive, inner) = unsafe {
                    (
                        OsStr::from_encoded_bytes_unchecked(&bytes[..end]),
                        OsStr::from_encoded_bytes_unchecked(&bytes[inner_start..]),
                    )
                };
                return Some((PathBuf::from(archive), PathBuf::from(inner)));
            }
        }
    })
}

/// [`archive_boundary_candidate`] for an app path: the archive (the path up to
/// and including the FIRST name carrying a supported archive extension) and the
/// names inside it (empty when the archive is the path's last name). No I/O.
///
/// Reads the path's canonical twin (a bridge value with none splits nowhere)
/// and scans its text left to right, root included, as the `std::path` form
/// scans its components, so the two agree: a scheme authority that looks like
/// an archive (`sftp://box.zip/…`) is the first match there too, and since it
/// names no file the split is `None`. A name is read as its native text
/// ([`archive_name_text`]), as the `std::path` form reads a component.
pub fn archive_boundary_candidate_at(path: &AppPath) -> Option<(AppPathBuf, RelativeAppPathBuf)> {
    let path = path.to_canonical().ok()?;
    let text = path.as_str();
    let root_len = path.root().as_str().len();
    let mut start = 0;
    let end = loop {
        let end = text[start..].find('/').map_or(text.len(), |offset| start + offset);
        let name = &text[start..end];
        if archive_name_text(name).is_some_and(|name| has_supported_archive_extension(&name)) {
            break end;
        }
        if end == text.len() {
            return None;
        }
        start = end + 1;
    };
    if end <= root_len {
        return None;
    }
    let archive = std::iter::successors(Some(&*path), |ancestor| ancestor.parent())
        .find(|ancestor| ancestor.as_str().len() == end)?;
    let inner = path.strip_prefix(archive)?.into_owned();
    Some((archive.to_owned(), inner))
}

/// The text an app-spelled `name` spells natively, which is what an extension is
/// read from: `name` itself when it holds no escape, else its native bytes when
/// they are valid UTF-8 (a literal escape-range code point, which the bridge
/// escapes through its bytes), and `None` for a name that isn't text natively.
/// The `std::path` forms read a component's bytes the same way.
pub fn archive_name_text(name: &str) -> Option<Cow<'_, str>> {
    if !name.chars().any(is_escape) {
        return Some(Cow::Borrowed(name));
    }
    let bytes = unescape_bytes(name).ok()?;
    String::from_utf8(bytes.into_owned()).ok().map(Cow::Owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_7z_names_in_utf16_and_a_zip_or_tar_in_bytes() {
        use crate::app_path::Namer;
        assert_eq!(ArchiveFormat::SevenZ.namer(), Namer::Units);
        for format in [
            ArchiveFormat::Zip,
            ArchiveFormat::Ooxml,
            ArchiveFormat::Tar(TarCodec::Gzip),
        ] {
            assert_eq!(format.namer(), Namer::Bytes, "{format:?}");
        }
    }

    #[test]
    fn the_typed_split_takes_the_first_archive_name_and_keeps_a_remote_root_spelled_exactly() {
        let split = |text: &str| {
            archive_boundary_candidate_at(AppPath::from_normalized(text).expect("canonical"))
                .map(|(archive, inner)| (archive.into_string(), inner.as_str().to_owned()))
        };
        let pair = |archive: &str, inner: &str| Some((archive.to_owned(), inner.to_owned()));

        assert_eq!(split("/x/a.zip/b/c.txt"), pair("/x/a.zip", "b/c.txt"));
        assert_eq!(split("/x/a.zip"), pair("/x/a.zip", ""));
        // Leftmost wins: a nested archive is a plain inner entry.
        assert_eq!(split("/x/a.zip/b.zip/c"), pair("/x/a.zip", "b.zip/c"));
        assert_eq!(
            split("sftp://test_user_1@testnas.local:22/srv/a.tar.gz/d"),
            pair("sftp://test_user_1@testnas.local:22/srv/a.tar.gz", "d")
        );
        assert_eq!(split("/x/plain/folder"), None);
        assert_eq!(split("/x/photo.jpg/y"), None);
        // An authority named like an archive is the first match, as the `std::path`
        // form reads it, and names no file.
        assert_eq!(split("sftp://box.zip/srv/a.zip/x"), None);
        // A name that isn't valid UTF-8 natively is never an archive.
        assert_eq!(split("/x/caf\u{10FEE9}.zip/y"), None);
    }

    #[test]
    fn every_label_round_trips_through_format_for_name() {
        // `Ooxml` is deliberately absent: it covers five suffixes, so no single
        // label can round-trip to it, and it answers `zip` (the container it is).
        // Every format that NAMES itself is here — that's what this pins.
        for format in [
            ArchiveFormat::Zip,
            ArchiveFormat::Tar(TarCodec::Plain),
            ArchiveFormat::Tar(TarCodec::Gzip),
            ArchiveFormat::Tar(TarCodec::Bzip2),
            ArchiveFormat::Tar(TarCodec::Xz),
            ArchiveFormat::Tar(TarCodec::Zstd),
            ArchiveFormat::Tar(TarCodec::Lz4),
            ArchiveFormat::Tar(TarCodec::Brotli),
            ArchiveFormat::Tar(TarCodec::Lzw),
            ArchiveFormat::SevenZ,
            ArchiveFormat::Lha,
            ArchiveFormat::Cab,
            ArchiveFormat::Compressed(Compression::Gzip),
            ArchiveFormat::Compressed(Compression::Bzip2),
            ArchiveFormat::Compressed(Compression::Xz),
            ArchiveFormat::Compressed(Compression::Zstd),
            ArchiveFormat::Compressed(Compression::Lz4),
            ArchiveFormat::Compressed(Compression::Brotli),
            ArchiveFormat::Compressed(Compression::Lzw),
        ] {
            assert_eq!(format_for_name(&format!("a.{}", format.label())), Some(format));
        }
    }

    #[test]
    fn detects_tar_codecs_by_suffix() {
        assert_eq!(format_for_name("a.tar"), Some(ArchiveFormat::Tar(TarCodec::Plain)));
        assert_eq!(format_for_name("a.tar.gz"), Some(ArchiveFormat::Tar(TarCodec::Gzip)));
        assert_eq!(format_for_name("a.TGZ"), Some(ArchiveFormat::Tar(TarCodec::Gzip)));
        assert_eq!(format_for_name("a.tar.xz"), Some(ArchiveFormat::Tar(TarCodec::Xz)));
        assert_eq!(format_for_name("a.txz"), Some(ArchiveFormat::Tar(TarCodec::Xz)));
        assert_eq!(format_for_name("a.tar.bz2"), Some(ArchiveFormat::Tar(TarCodec::Bzip2)));
        assert_eq!(format_for_name("a.tbz2"), Some(ArchiveFormat::Tar(TarCodec::Bzip2)));
        assert_eq!(format_for_name("a.tar.zst"), Some(ArchiveFormat::Tar(TarCodec::Zstd)));
        assert_eq!(format_for_name("a.tzst"), Some(ArchiveFormat::Tar(TarCodec::Zstd)));
        assert_eq!(format_for_name("a.zip"), Some(ArchiveFormat::Zip));
        assert_eq!(format_for_name("a.7z"), Some(ArchiveFormat::SevenZ));
    }

    #[test]
    fn lz4_brotli_and_compress_tars_route_to_tar_with_their_aliases() {
        for (name, codec) in [
            ("a.tar.lz4", TarCodec::Lz4),
            ("a.tlz4", TarCodec::Lz4),
            ("a.tar.br", TarCodec::Brotli),
            ("a.tbr", TarCodec::Brotli),
            ("a.tar.Z", TarCodec::Lzw),
            ("a.tZ", TarCodec::Lzw),
            ("A.TAR.LZ4", TarCodec::Lz4),
        ] {
            assert_eq!(format_for_name(name), Some(ArchiveFormat::Tar(codec)), "{name}");
            assert!(ArchiveFormat::Tar(codec).is_sequential(), "{name}");
        }
        // `.taz` is gzip to libarchive but `compress` to 7-Zip, so it names no
        // format rather than a guess.
        assert_eq!(format_for_name("a.taz"), None);
        // The bare suffixes stay single compressed files.
        assert_eq!(
            format_for_name("a.lz4"),
            Some(ArchiveFormat::Compressed(Compression::Lz4))
        );
        assert_eq!(
            format_for_name("a.br"),
            Some(ArchiveFormat::Compressed(Compression::Brotli))
        );
        assert_eq!(
            format_for_name("a.Z"),
            Some(ArchiveFormat::Compressed(Compression::Lzw))
        );
        assert_eq!(decompressed_name("a.tar.lz4"), None);
    }

    #[test]
    fn lzh_and_lha_are_one_random_access_format() {
        for name in ["old.lzh", "old.lha", "OLD.LZH", "Game.Lha"] {
            assert_eq!(format_for_name(name), Some(ArchiveFormat::Lha), "{name}");
        }
        assert_eq!(format_for_name(".lzh"), None);
        assert!(!ArchiveFormat::Lha.is_sequential());
        assert_eq!(ArchiveFormat::Lha.namer(), crate::app_path::Namer::Bytes);
        assert_eq!(decompressed_name("old.lzh"), None);
    }

    #[test]
    fn a_cab_is_one_sequential_format() {
        for name in ["setup.cab", "DRIVER.CAB", "Data1.Cab"] {
            assert_eq!(format_for_name(name), Some(ArchiveFormat::Cab), "{name}");
        }
        assert_eq!(format_for_name(".cab"), None);
        assert!(ArchiveFormat::Cab.is_sequential());
        assert_eq!(ArchiveFormat::Cab.namer(), crate::app_path::Namer::Bytes);
        assert_eq!(decompressed_name("setup.cab"), None);
    }

    #[test]
    fn tar_gz_wins_over_bare_tar_or_gz() {
        // The `.tar.gz` suffix is gzip-compressed, not the plain `.tar` its
        // substring suggests, nor a single compressed file named `backup.tar`.
        assert_eq!(
            format_for_name("backup.tar.gz"),
            Some(ArchiveFormat::Tar(TarCodec::Gzip))
        );
        assert_eq!(format_for_name("backup.tgz"), Some(ArchiveFormat::Tar(TarCodec::Gzip)));
        assert_eq!(
            format_for_name("backup.tar.zst"),
            Some(ArchiveFormat::Tar(TarCodec::Zstd))
        );
    }

    #[test]
    fn a_bare_compressed_file_is_a_one_file_folder() {
        for (name, codec) in [
            ("notes.txt.gz", Compression::Gzip),
            ("notes.txt.bz2", Compression::Bzip2),
            ("notes.txt.xz", Compression::Xz),
            ("notes.txt.zst", Compression::Zstd),
            ("notes.txt.lz4", Compression::Lz4),
            ("notes.txt.br", Compression::Brotli),
            ("notes.txt.Z", Compression::Lzw),
            ("NOTES.TXT.GZ", Compression::Gzip),
        ] {
            assert_eq!(format_for_name(name), Some(ArchiveFormat::Compressed(codec)), "{name}");
            assert!(has_supported_archive_extension(name), "{name}");
        }
        // A suffix with no stem is a dotfile, as for every other format.
        assert_eq!(format_for_name(".gz"), None);
        let compressed = ArchiveFormat::Compressed(Compression::Gzip);
        assert!(compressed.is_sequential());
        assert_eq!(compressed.namer(), crate::app_path::Namer::Bytes);
    }

    #[test]
    fn the_decompressed_name_drops_the_matched_suffix_only() {
        assert_eq!(decompressed_name("notes.txt.gz"), Some("notes.txt"));
        assert_eq!(decompressed_name("NOTES.TXT.GZ"), Some("NOTES.TXT"));
        assert_eq!(decompressed_name("archive.Z"), Some("archive"));
        assert_eq!(decompressed_name("dump.sql.zst"), Some("dump.sql"));
        // Not a single compressed file: a tar, a zip, a plain file.
        assert_eq!(decompressed_name("backup.tar.gz"), None);
        assert_eq!(decompressed_name("a.zip"), None);
        assert_eq!(decompressed_name("notes.txt"), None);
    }

    #[test]
    fn extension_check_is_case_insensitive_and_needs_a_real_stem() {
        assert!(has_supported_archive_extension("foo.zip"));
        assert!(has_supported_archive_extension("foo.ZIP"));
        assert!(has_supported_archive_extension("archive.name.zip"));
        // Not archives:
        assert!(!has_supported_archive_extension("foo.txt"));
        // A name that IS the word "zip" with no dot is not an archive.
        assert!(!has_supported_archive_extension("zip"));
        // A dotfile with no stem (`.zip`) has no extension.
        assert!(!has_supported_archive_extension(".zip"));
        // The archive extension must be the LAST one.
        assert!(!has_supported_archive_extension("foo.zip.txt"));
    }

    #[test]
    fn non_archives_and_dotfiles_are_none() {
        assert_eq!(format_for_name("notes.txt"), None);
        assert_eq!(format_for_name("tar"), None);
        // A dotfile with no stem is not an archive.
        assert_eq!(format_for_name(".tar"), None);
        assert_eq!(format_for_name(".zip"), None);
        assert_eq!(format_for_name(".7z"), None);
    }

    #[test]
    fn ooxml_documents_and_app_packages_are_browsable_containers() {
        for name in ["report.docx", "sheet.xlsx", "deck.pptx", "lib.jar", "app.apk"] {
            assert_eq!(format_for_name(name), Some(ArchiveFormat::Ooxml), "{name}");
            assert!(has_supported_archive_extension(name), "{name} should be browsable");
        }
        // Case-insensitive, and the "needs a real stem" rule still applies.
        assert_eq!(format_for_name("REPORT.DOCX"), Some(ArchiveFormat::Ooxml));
        assert_eq!(format_for_name(".docx"), None);
        assert_eq!(format_for_name("docx"), None);
        // A document is a zip container, so it reads like one and says so.
        assert!(!ArchiveFormat::Ooxml.is_sequential());
        assert_eq!(ArchiveFormat::Ooxml.label(), "zip");
    }

    #[test]
    fn a_document_container_is_a_distinct_format_from_a_plain_zip() {
        // The distinction the write guard rests on: `ensure_zip_writable` admits
        // `Zip` and nothing else, so `.docx != Zip` is what makes a Word document
        // unmutatable by construction rather than by a rule someone remembers.
        assert_ne!(format_for_name("report.docx"), format_for_name("archive.zip"));
        assert_eq!(format_for_name("archive.zip"), Some(ArchiveFormat::Zip));
    }

    #[test]
    fn sequential_class_is_correct_per_format() {
        assert!(!ArchiveFormat::Zip.is_sequential());
        assert!(!ArchiveFormat::Tar(TarCodec::Plain).is_sequential());
        assert!(ArchiveFormat::Tar(TarCodec::Gzip).is_sequential());
        assert!(ArchiveFormat::SevenZ.is_sequential());
    }

    #[test]
    fn candidate_splits_at_the_archive_component() {
        let (zip, inner) = archive_boundary_candidate(Path::new("/a/foo.zip/inner/b.txt")).expect("boundary");
        assert_eq!(zip, PathBuf::from("/a/foo.zip"));
        assert_eq!(inner, PathBuf::from("inner/b.txt"));
    }

    #[test]
    fn candidate_matches_a_trailing_archive_with_empty_inner() {
        let (zip, inner) = archive_boundary_candidate(Path::new("/a/foo.zip")).expect("boundary");
        assert_eq!(zip, PathBuf::from("/a/foo.zip"));
        assert_eq!(inner, PathBuf::from(""));
    }

    #[test]
    fn candidate_keeps_a_remote_volume_prefix_spelled_with_two_slashes() {
        // A remote volume spells its paths `<scheme>://<authority>/…`, which is
        // RELATIVE in `Path`'s terms, so a components rebuild collapses the `//`
        // into `sftp:/…`. That spelling is no longer a path the frontend can do
        // parent arithmetic on, which is how Backspace inside a remote archive
        // went dead and `..` landed on the volume root (ERR-J2U6A).
        //
        // Asserted on the STRING, never on `PathBuf` equality: `Path`'s `Eq` is a
        // component compare, so `sftp:/a` and `sftp://a` compare equal and a
        // `assert_eq!(zip, PathBuf::from(…))` passes on the collapsed spelling.
        let (zip, inner) = archive_boundary_candidate(Path::new(
            "sftp://test_user_1@testnas.local:22/srv/data/foo.zip/inner/b.txt",
        ))
        .expect("boundary");
        assert_eq!(
            zip.to_str().expect("utf-8"),
            "sftp://test_user_1@testnas.local:22/srv/data/foo.zip"
        );
        assert_eq!(inner, PathBuf::from("inner/b.txt"));
    }

    #[test]
    fn candidate_is_none_without_an_archive_component() {
        assert!(archive_boundary_candidate(Path::new("/a/b/c.txt")).is_none());
        assert!(archive_boundary_candidate(Path::new("/a/b/c")).is_none());
    }

    #[test]
    fn candidate_is_case_insensitive_mid_path() {
        let (zip, inner) = archive_boundary_candidate(Path::new("/a/FOO.ZIP/x")).expect("boundary");
        assert_eq!(zip, PathBuf::from("/a/FOO.ZIP"));
        assert_eq!(inner, PathBuf::from("x"));
    }

    #[test]
    fn candidate_leftmost_wins_so_nested_archives_are_not_recursed() {
        // The inner `b.zip` is a plain entry inside `a.zip`, not a second
        // boundary: the leftmost archive component wins.
        let (zip, inner) = archive_boundary_candidate(Path::new("/a.zip/b.zip/x")).expect("boundary");
        assert_eq!(zip, PathBuf::from("/a.zip"));
        assert_eq!(inner, PathBuf::from("b.zip/x"));
    }

    #[test]
    fn candidates_list_every_archive_component_left_to_right_sliced() {
        let found: Vec<(String, String)> =
            archive_boundary_candidates(Path::new("sftp://nas/backups.zip/r/Browse snapshots/latest/b.zip/x/"))
                .map(|(zip, inner)| (zip.to_string_lossy().into_owned(), inner.to_string_lossy().into_owned()))
                .collect();
        assert_eq!(
            found,
            [
                (
                    "sftp://nas/backups.zip".to_string(),
                    "r/Browse snapshots/latest/b.zip/x/".to_string()
                ),
                (
                    "sftp://nas/backups.zip/r/Browse snapshots/latest/b.zip".to_string(),
                    "x/".to_string()
                ),
            ]
        );
        assert_eq!(archive_boundary_candidates(Path::new("")).count(), 0);
        assert_eq!(archive_boundary_candidates(Path::new("/a/b.txt")).count(), 0);
    }

    #[test]
    fn candidate_splits_a_double_extension_at_the_whole_component() {
        // `.tar.gz` is one path component, so the split includes the full name —
        // never `foo.tar` with `.gz` as inner.
        let (zip, inner) = archive_boundary_candidate(Path::new("/a/foo.tar.gz/inner/b.txt")).expect("boundary");
        assert_eq!(zip, PathBuf::from("/a/foo.tar.gz"));
        assert_eq!(inner, PathBuf::from("inner/b.txt"));
    }
}
