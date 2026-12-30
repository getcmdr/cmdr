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

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::app_path::{AppPath, AppPathBuf, PathArithmetic, RelativeAppPathBuf, native_text_of};
#[path = "archive_extensions.rs"]
mod extensions;
#[path = "archive_stem.rs"]
mod stem;

pub use extensions::{
    AddedKind, ArchiveExtensionOverrides, ArchiveExtensions, NameVerdict, archive_extensions,
    archive_extensions_generation, is_built_in_archive_extension, set_archive_extensions,
};
pub use stem::archive_stem;

/// The archive formats Cmdr browses as folders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveFormat {
    /// A zip archive (the first-class, read+write format).
    Zip,
    /// A zip-container DOCUMENT or app package: `.docx`, `.xlsx`, `.pptx`, `.jar`,
    /// `.apk`, `.epub`, `.ipa`, `.xpi`, `.vsix`, `.whl`. A zip in every byte, read
    /// and edited like one (#1736), and its own variant because what's around the
    /// bytes differs: an edit adds no `__MACOSX` sidecar to it, Compress never
    /// creates one, and its Enter default is Open, not Browse. Why, and what keeps a
    /// document intact: `crates/cmdr-archive/DETAILS.md` § "Document containers are
    /// zips you can edit".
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
    /// A RAR archive, RAR 5 or RAR 4 (read-only, forever: Cmdr has no RAR
    /// encoder). Which of the two it is lives in the bytes, not the name, so the
    /// parsed index carries it and this enum doesn't.
    Rar,
    /// A disk image (read-only): a disk or a disc in one file. Named as a file system names,
    /// and random-access: a `.dmg`'s chunks unpack one by one, and an `.iso` isn't packed.
    DiskImage(DiskImageKind),
    /// A macOS installer package (read-only): a xar archive.
    Pkg,
}

/// Which disk image a NAME says a file is. What's in it is the bytes' to say, and one reader
/// opens both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskImageKind {
    /// `.dmg`: Apple's UDIF container around a disk with HFS+ or APFS volumes.
    Dmg,
    /// `.iso`: a disc, with ISO 9660 or UDF.
    Iso,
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
    /// `.taz`: gzip to libarchive, Unix `compress` to 7-Zip, so the name means
    /// either. The stream's own magic (`1f 8b` or `1f 9d`) picks, so both open.
    GzipOrLzw,
}

impl TarCodec {
    /// The whole-stream compressions this tar may be wrapped in: none for a plain
    /// `.tar`, one for most names, and for `.taz` the two its name may mean, which
    /// the stream's magic tells apart. One decoder set serves both a compressed
    /// tar and a single compressed file.
    pub const fn compressions(self) -> &'static [Compression] {
        match self {
            TarCodec::Plain => &[],
            TarCodec::Gzip => &[Compression::Gzip],
            TarCodec::Bzip2 => &[Compression::Bzip2],
            TarCodec::Xz => &[Compression::Xz],
            TarCodec::Zstd => &[Compression::Zstd],
            TarCodec::Lz4 => &[Compression::Lz4],
            TarCodec::Brotli => &[Compression::Brotli],
            TarCodec::Lzw => &[Compression::Lzw],
            TarCodec::GzipOrLzw => &[Compression::Gzip, Compression::Lzw],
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
    /// `tar.bz2`, `tar.xz`, `tar.zst`, `tar.lz4`, `tar.br`, `tar.Z`, `taz`, `7z`, `lzh`, `cab`, and for a
    /// single compressed file `gz`,
    /// `bz2`, `xz`, `zst`, `lz4`, `br`, `Z`. The canonical suffix without its dot,
    /// so it round-trips through [`format_for_name`].
    ///
    /// [`Ooxml`](Self::Ooxml) is the one exception, and can't be otherwise: it
    /// covers ten suffixes, so no single label round-trips to it. It answers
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
            ArchiveFormat::Tar(TarCodec::GzipOrLzw) => "taz",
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
            ArchiveFormat::Rar => "rar",
            ArchiveFormat::DiskImage(DiskImageKind::Dmg) => "dmg",
            ArchiveFormat::DiskImage(DiskImageKind::Iso) => "iso",
            ArchiveFormat::Pkg => "pkg",
        }
    }

    /// Whether extracting from this format is inherently SEQUENTIAL: the whole
    /// stream (or a solid block) must be decoded front-to-back, so there's no
    /// cheap random access to an arbitrary entry. A plain `.tar` and a `.zip` are
    /// random-access, and so is an LZH; a compressed tar, 7z, a cabinet, an
    /// installer package, and a single compressed file are sequential.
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
            // Every RAR, solid or not: the one-pass producer seeks past an
            // unwanted non-solid member without decoding it, so routing a
            // non-solid archive through it costs nothing extra, and the solid
            // flag (per archive, in the bytes) never has to reach this
            // name-only answer.
            ArchiveFormat::Rar => true,
            // Every chunk unpacks on its own.
            ArchiveFormat::DiskImage(_) => false,
            // The files it installs are one packed stream.
            ArchiveFormat::Pkg => true,
        }
    }

    /// How this format stores entry names, which picks the escape alphabet a path inside
    /// it takes: 7z writes UTF-16, zip and tar raw bytes (UTF-8 or a legacy code page),
    /// a single compressed file names its one entry from bytes too (the outer name or
    /// gzip's header), and RAR UTF-8 (RAR 5) or OEM bytes (RAR 4), both decoded to text
    /// by its parser. What an archive volume answers for `Volume::namer`.
    pub const fn namer(self) -> crate::app_path::Namer {
        match self {
            ArchiveFormat::Zip
            | ArchiveFormat::Ooxml
            | ArchiveFormat::Tar(_)
            | ArchiveFormat::Lha
            | ArchiveFormat::Cab
            | ArchiveFormat::Compressed(_)
            | ArchiveFormat::Rar
            | ArchiveFormat::DiskImage(_)
            | ArchiveFormat::Pkg => crate::app_path::Namer::Bytes,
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
///
/// A later part of a multi-volume RAR (`x.part2.rar`, `x.part03.rar`) is NOT an
/// archive either: only the set's first part is browsable, and it reads the
/// others as siblings. `x.part1.rar`, `x.part01.rar`, and a plain `x.rar` are.
/// The check runs before the suffix table, so reshaping the table can't drop it.
///
/// Reads the table in force ([`extensions`]): a suffix the person
/// removed is `None`, and so is one they ADDED, whose format only its bytes can say
/// ([`archive_name_verdict`] tells the two apart). ❌ Never default that `None` to a
/// format: a caller that needs one for an archive name takes the confirmed or
/// registered one.
pub fn format_for_name(name: &str) -> Option<ArchiveFormat> {
    matching_suffix(name).map(|(_, format)| format)
}

/// What `name` says about being a browsable archive under the table in force: a
/// built-in suffix with its format, a suffix the person added (format by bytes
/// only), or `None` for a plain file. Suffix-only, no I/O.
pub fn archive_name_verdict(name: &str) -> Option<NameVerdict> {
    extensions::with_table(|table| table.verdict(name))
}

/// The format `name` denotes by the BUILT-IN table alone, whatever the person
/// edited: what a fresh compress writes (`creatable_format`), which is about the
/// format the name asks for, not about whether Cmdr browses such names.
pub fn builtin_format_for_name(name: &str) -> Option<ArchiveFormat> {
    ArchiveExtensions::BUILT_IN.format_for_name(name)
}

/// The format a name denotes ONLY once its bytes confirm it: a SNIFF-CONFIRMED
/// candidate, the second tier of the one suffix vocabulary. Today that is a
/// self-extracting RAR (`setup.exe`, a Windows stub with a RAR archive appended).
///
/// ❗ Deliberately NOT part of [`format_for_name`]: an `.exe` is a plain file in
/// every listing (`is_archive` stays false, no Enter popup, no `archive` role),
/// because the bytes, up to ~1 MiB of them, are the only thing that says whether
/// one holds an archive. Only the places that already do I/O to confirm (navigation
/// entering a path, the host's route) ask this tier, through
/// [`sfx_boundary_candidate_at`]. `crates/cmdr-archive/DETAILS.md` § "Self-extracting RAR".
pub fn sniffed_format_for_name(name: &str) -> Option<ArchiveFormat> {
    let lower = name.to_ascii_lowercase();
    SNIFFED_SUFFIXES
        .iter()
        .find(|(suffix, _)| lower.ends_with(suffix) && lower.len() > suffix.len())
        .map(|(_, format)| *format)
}

/// The suffixes of the sniff-confirmed tier ([`sniffed_format_for_name`]). Kept
/// beside, not inside, the direct table: its rows are what `is_archive` and every
/// pure string split believe without reading a byte. A person can't add one of these
/// ([`ArchiveExtensions::from_overrides`] drops it), so the two tiers never overlap.
pub(crate) const SNIFFED_SUFFIXES: &[(&str, ArchiveFormat)] = &[(".exe", ArchiveFormat::Rar)];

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

/// The suffix entry `name` matches under the table in force
/// ([`extensions`]), as its byte length and its format.
fn matching_suffix(name: &str) -> Option<(usize, ArchiveFormat)> {
    extensions::with_table(|table| match matching_suffix_in(table, name)? {
        (len, NameVerdict::Known(format)) => Some((len, format)),
        (_, NameVerdict::Added(_)) => None,
    })
}

/// The suffix `name` matches under `table`, as its byte length and its verdict: the
/// pure core every name question delegates to. Case-insensitive, and the suffix must
/// be preceded by a real stem (a leading-dot dotfile like `.tar` is not an archive),
/// matching `Path::extension`'s "needs a stem" rule.
///
/// The LONGEST matching suffix decides, built-in and added alike: `x.tar.gz` is a
/// gzip tar even beside an added `.gz`-ending suffix that's shorter, and when that
/// longest suffix is a REMOVED built-in the name is a plain file (removing `.tar.gz`
/// doesn't make `x.tar.gz` a `.gz`). A later RAR part is never an archive, whatever
/// the table says.
pub(crate) fn matching_suffix_in(table: &ArchiveExtensions, name: &str) -> Option<(usize, NameVerdict)> {
    let lower = name.to_ascii_lowercase();
    if names_a_later_rar_part(&lower) {
        return None;
    }
    // The table is ordered so the first match is the longest built-in one.
    let built_in = SUFFIXES
        .iter()
        .find(|(suffix, _)| lower.ends_with(suffix) && lower.len() > suffix.len());
    let added = if table.added().is_empty() {
        None
    } else {
        // Unicode lowercase, as the person's entry was normalized (and as the frontend
        // compares): an added suffix may be any script.
        let lower = name.to_lowercase();
        table
            .added()
            .iter()
            .find(|(suffix, _)| lower.ends_with(suffix.as_str()) && lower.len() > suffix.len())
            .map(|(suffix, kind)| (suffix.len(), *kind))
    };
    if let Some((added, kind)) = added
        && built_in.is_none_or(|(suffix, _)| added > suffix.len())
    {
        return Some((added, NameVerdict::Added(kind)));
    }
    let (suffix, format) = built_in?;
    (!table.removes(suffix)).then_some((suffix.len(), NameVerdict::Known(*format)))
}

// Ordered longest-first so `.tar.gz` matches before `.tar` or `.gz`. The FE
// mirror's test parses this table, so keep its `(".suffix", …)` shape.
pub(crate) const SUFFIXES: &[(&str, ArchiveFormat)] = &[
    (".tar.gz", ArchiveFormat::Tar(TarCodec::Gzip)),
    (".tar.bz2", ArchiveFormat::Tar(TarCodec::Bzip2)),
    (".tar.xz", ArchiveFormat::Tar(TarCodec::Xz)),
    (".tar.zst", ArchiveFormat::Tar(TarCodec::Zstd)),
    (".tar.lz4", ArchiveFormat::Tar(TarCodec::Lz4)),
    (".tar.br", ArchiveFormat::Tar(TarCodec::Brotli)),
    (".tar.z", ArchiveFormat::Tar(TarCodec::Lzw)),
    // The short aliases bsdtar (libarchive) or 7-Zip (`.tlz4` and `.tbr`
    // from the 7-Zip-zstd fork) recognize. `.tz` is libarchive's `.tZ`.
    // `.taz` is gzip to libarchive and `compress` to 7-Zip, so its magic picks.
    (".tgz", ArchiveFormat::Tar(TarCodec::Gzip)),
    (".tbz2", ArchiveFormat::Tar(TarCodec::Bzip2)),
    (".tbz", ArchiveFormat::Tar(TarCodec::Bzip2)),
    (".txz", ArchiveFormat::Tar(TarCodec::Xz)),
    (".tzst", ArchiveFormat::Tar(TarCodec::Zstd)),
    (".tlz4", ArchiveFormat::Tar(TarCodec::Lz4)),
    (".tbr", ArchiveFormat::Tar(TarCodec::Brotli)),
    (".tz", ArchiveFormat::Tar(TarCodec::Lzw)),
    (".taz", ArchiveFormat::Tar(TarCodec::GzipOrLzw)),
    (".tar", ArchiveFormat::Tar(TarCodec::Plain)),
    (".zip", ArchiveFormat::Zip),
    (".7z", ArchiveFormat::SevenZ),
    (".lzh", ArchiveFormat::Lha),
    (".lha", ArchiveFormat::Lha),
    (".cab", ArchiveFormat::Cab),
    (".rar", ArchiveFormat::Rar),
    (".dmg", ArchiveFormat::DiskImage(DiskImageKind::Dmg)),
    (".iso", ArchiveFormat::DiskImage(DiskImageKind::Iso)),
    (".pkg", ArchiveFormat::Pkg),
    // Comic book archives: a renamed RAR, 7z, tar, or zip. A `.cbz` is a zip
    // its owner assembled from images, so it's as writable as one.
    (".cbr", ArchiveFormat::Rar),
    (".cb7", ArchiveFormat::SevenZ),
    (".cbt", ArchiveFormat::Tar(TarCodec::Plain)),
    (".cbz", ArchiveFormat::Zip),
    // Zip containers that are a DOCUMENT or an app package, not an archive
    // the user assembled. Browsable (they really are zips), never writable.
    (".docx", ArchiveFormat::Ooxml),
    (".xlsx", ArchiveFormat::Ooxml),
    (".pptx", ArchiveFormat::Ooxml),
    (".jar", ArchiveFormat::Ooxml),
    (".apk", ArchiveFormat::Ooxml),
    // E-books (EPUB), iOS apps, Firefox add-ons, VS Code extensions, and
    // Python wheels: each one a plain zip by its format's spec.
    (".epub", ArchiveFormat::Ooxml),
    (".ipa", ArchiveFormat::Ooxml),
    (".xpi", ArchiveFormat::Ooxml),
    (".vsix", ArchiveFormat::Ooxml),
    (".whl", ArchiveFormat::Ooxml),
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

/// Whether `name` is a LATER part of a multi-volume RAR set, by name alone:
/// `<stem>.partN.rar` with N above one (leading zeros don't count), or an
/// old-style `<stem>.r00`–`<stem>.r99`. Such a part is never a browsable
/// archive (only the first part opens the set) and a listing shows it dimmed.
///
/// ❌ Not `.s00` and beyond: `.s19` / `.s28` / `.s37` are Motorola S-record
/// firmware files, and a set past `.r99` (over 101 old-style parts) is rare;
/// those parts still read fine as siblings, they just don't dim. Name-only, so
/// a lone `notes.part2.rar` that belongs to no set dims too (accepted).
pub fn is_archive_continuation_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    names_a_later_rar_part(&lower) || names_an_old_style_rar_part(&lower)
}

/// The name of the FIRST part of the multi-volume RAR set `name` is a later part
/// of ([`is_archive_continuation_name`]), or `None` when it's no later part:
/// `<stem>.partN.rar` → `<stem>.part1.rar` with N's zero padding kept
/// (`.part07.rar` → `.part01.rar`), and `<stem>.rNN` → `<stem>.rar`. Spelled in
/// the part's own case (`BACKUP.R00` → `BACKUP.RAR`), since a set's parts share
/// one spelling. Name-only: whether that part is THERE is the caller's lookup.
pub fn archive_set_first_part_name(name: &str) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    // ASCII lowercasing keeps every byte offset, so offsets into `lower` slice `name`.
    if names_a_later_rar_part(&lower) {
        let digits_start = lower.rfind(".part")? + ".part".len();
        let digits_end = lower.len() - ".rar".len();
        let width = digits_end - digits_start;
        return Some(format!(
            "{}{:0>width$}{}",
            &name[..digits_start],
            1,
            &name[digits_end..]
        ));
    }
    if names_an_old_style_rar_part(&lower) {
        let dot = lower.rfind('.')?;
        let r = &name[dot + 1..dot + 2];
        let rest = if r == "R" { "AR" } else { "ar" };
        return Some(format!("{}{r}{rest}", &name[..=dot]));
    }
    None
}

/// Whether a lowercased `name` is `<stem>.rNN` (two digits).
fn names_an_old_style_rar_part(lower: &str) -> bool {
    match lower.rsplit_once('.') {
        Some((stem, extension)) => {
            !stem.is_empty()
                && extension.len() == 3
                && extension.starts_with('r')
                && extension[1..].bytes().all(|b| b.is_ascii_digit())
        }
        None => false,
    }
}

/// Whether a lowercased `name` is `<stem>.partN.rar` with N above one (leading
/// zeros don't count): a continuation volume of a multi-volume RAR set.
fn names_a_later_rar_part(lower: &str) -> bool {
    let Some(stem) = lower.strip_suffix(".rar") else {
        return false;
    };
    let Some((before, digits)) = stem.rsplit_once(".part") else {
        return false;
    };
    if before.is_empty() || digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let number = digits.trim_start_matches('0');
    !number.is_empty() && number != "1"
}

/// How many archives deep Cmdr browses, the outermost included: `a.zip/b.tar.gz/`
/// is two. An archive below this many levels stays a file, and listing it answers
/// [`VolumeError::NestedArchive`](crate::volume::VolumeError::NestedArchive).
///
/// Each level below the first is unpacked to a local copy before it parses, so
/// this bounds both the copies one path can hold and the decoders it stacks.
pub const MAX_ARCHIVE_NESTING: usize = 4;

/// The archive format the last component of `path` denotes (see
/// [`format_for_name`]).
pub fn format_for_path(path: &Path) -> Option<ArchiveFormat> {
    path.file_name().and_then(|n| n.to_str()).and_then(format_for_name)
}

/// Whether `name` ends in a browsable-archive extension. A pure string check, no
/// I/O: it's what `FileEntry::new` sets `is_archive` from, for every entry of
/// every listing.
///
/// True for a suffix the person added too ([`NameVerdict::Added`]), whose format the
/// confirm finds in its bytes; false for a built-in they removed.
pub fn has_supported_archive_extension(name: &str) -> bool {
    extensions::with_table(|table| table.names_archive(name))
}

/// The extension-only boundary candidate (no I/O). If a path component (scanning
/// from the root) carries a supported archive extension, split there: return
/// `(archive_path, inner_path)` where `archive_path` is the path up to and
/// including the FIRST such component and `inner_path` is the remainder (empty
/// when the archive component is the last one).
///
/// Leftmost match wins, so a nested `a.zip/b.zip/…` splits at `a.zip` with
/// `b.zip/…` as its inner path: the outermost archive is the one on the disk.
/// The host routes the levels below it one at a time
/// ([`archive_boundary_candidates`], up to [`MAX_ARCHIVE_NESTING`]).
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
/// Reads the path's canonical twin (a row-spelled value with none splits nowhere)
/// and scans its text left to right, root included, as the `std::path` form
/// scans its components, so the two agree: a scheme authority that looks like
/// an archive (`sftp://box.zip/…`) is the first match there too, and since it
/// names no file the split is `None`. A name is read as its native text
/// ([`AppName::native_text`](crate::app_path::AppName::native_text)), as the `std::path` form reads a component.
pub fn archive_boundary_candidate_at(path: &AppPath) -> Option<(AppPathBuf, RelativeAppPathBuf)> {
    extensions::with_table(|table| archive_boundary_candidate_at_in(table, path))
}

/// [`archive_boundary_candidate_at`] under `table` rather than the table in force:
/// for a route that took one snapshot of the table and asks all its questions of it.
pub fn archive_boundary_candidate_at_in(
    table: &ArchiveExtensions,
    path: &AppPath,
) -> Option<(AppPathBuf, RelativeAppPathBuf)> {
    boundary_candidates_at(path, |name| table.names_archive(name)).next()
}

/// EVERY archive-named name in `path` under `table`, left to right, each split as
/// [`archive_boundary_candidate_at`] splits the first. For a confirm that finds the
/// leftmost one is a FOLDER (a real folder named `mods.ktmod`): the archive, if any,
/// is a later one. No I/O.
pub fn archive_boundary_candidates_at_in<'a>(
    table: &'a ArchiveExtensions,
    path: &AppPath,
) -> impl Iterator<Item = (AppPathBuf, RelativeAppPathBuf)> + 'a {
    boundary_candidates_at(path, move |name| table.names_archive(name))
}

/// [`archive_boundary_candidate_at`] that ALSO splits at a sniff-confirmed
/// candidate ([`sniffed_format_for_name`]: an `.exe`), for the host's route and
/// the sites that confirm by reading bytes anyway. Still pure string work, no I/O,
/// and still unconfirmed: a caller must not treat the split as an archive until
/// the probe says so. Every other caller keeps the direct split, so a path that
/// merely passes through an `.exe` costs nothing there.
pub fn sfx_boundary_candidate_at(path: &AppPath) -> Option<(AppPathBuf, RelativeAppPathBuf)> {
    extensions::with_table(|table| sfx_boundary_candidate_at_in(table, path))
}

/// [`sfx_boundary_candidate_at`] under `table` (see [`archive_boundary_candidate_at_in`]).
pub fn sfx_boundary_candidate_at_in(
    table: &ArchiveExtensions,
    path: &AppPath,
) -> Option<(AppPathBuf, RelativeAppPathBuf)> {
    boundary_candidates_at(path, |name| {
        table.names_archive(name) || sniffed_format_for_name(name).is_some()
    })
    .next()
}

/// Every split of `path` at a name `names_archive` accepts, left to right. A first
/// match inside the root (a scheme authority named like an archive) names no file,
/// so it ends the scan with nothing, as the `std::path` form reads it.
fn boundary_candidates_at<'a>(
    path: &AppPath,
    names_archive: impl Fn(&str) -> bool + 'a,
) -> impl Iterator<Item = (AppPathBuf, RelativeAppPathBuf)> + 'a {
    let path = path.to_canonical().ok().map(std::borrow::Cow::into_owned);
    let root_len = path.as_ref().map_or(0, |path| path.root().spelling().len());
    let mut start = Some(0);
    std::iter::from_fn(move || {
        let path = path.as_ref()?;
        let text = path.spelling();
        loop {
            let from = start?;
            let end = text[from..].find('/').map_or(text.len(), |offset| from + offset);
            start = (end < text.len()).then_some(end + 1);
            if !native_text_of(&text[from..end]).is_some_and(|name| names_archive(&name)) {
                continue;
            }
            if end <= root_len {
                start = None;
                return None;
            }
            let archive = std::iter::successors(Some(&**path), |ancestor| ancestor.parent())
                .find(|ancestor| ancestor.spelling().len() == end)?;
            let inner = path.strip_prefix(archive)?.into_owned();
            return Some((archive.to_owned(), inner));
        }
    })
}

#[cfg(test)]
#[path = "archive_format_test.rs"]
mod tests;
