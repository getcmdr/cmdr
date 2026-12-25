//! Typed errors for the archive reading core.
//!
//! Every failure mode the reader can hit is a distinct variant, so callers
//! classify by pattern-matching, never by inspecting the message string. The
//! `String` payloads are for display /
//! logging only.

use cmdr_fs::error_detail::ErrorDetail;
use cmdr_fs::log_error::{ErrorLogText, ErrorText, write_plain};
use cmdr_fs::log_private::LogPrivate;
use rc_zip::error::{Error as RcZipError, FormatError};

use super::damage::DamagedStream;

/// A failure while parsing or reading an archive, in any format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArchiveError {
    /// The bytes are not an archive of the format asked for at all: a zip with
    /// no end-of-central-directory record, a RAR without its signature. This is
    /// what feeding a 7z or a plain file to the zip reader produces (magic-byte
    /// format detection is the routing layer's job, not ours).
    NotAnArchive,

    /// The archive is of its format, but its directory or an entry header is
    /// corrupt or truncated: a zip's EOCD was found but the structure past it
    /// didn't parse, a RAR header failed its CRC, or the file ended mid-record.
    Corrupt(String),

    /// The requested entry is encrypted and no password is available to decrypt
    /// it (browsing still works — the names live in the central directory). The
    /// volume layer maps this to a typed "needs a password" signal the frontend
    /// prompts on; supply a password (per-archive) and the read is retried.
    Encrypted,

    /// A password was supplied but it's wrong. Distinct from [`Self::Encrypted`]
    /// (no password) so the frontend can say "that password didn't work" rather
    /// than re-prompting from scratch. Detected at open for zip AES (2-byte
    /// verifier) and 7z, and late (end-of-stream CRC mismatch) for legacy
    /// ZipCrypto, whose 1-byte open check false-accepts ~1/256 of wrong passwords.
    WrongPassword,

    /// The archive is a valid zip but uses something we can't handle: a
    /// compression method this build doesn't decode, or an unsupported LZMA
    /// variant.
    Unsupported(String),

    /// The archive asks for more memory than we grant: its synthesized directory
    /// tree exceeds our node-count cap (a small central directory that expands
    /// into a huge in-memory tree), or a decoder would need more than its limit
    /// (an xz block naming a dictionary past `format::XZ_MEMORY_LIMIT_KIB`).
    /// Browsing is refused rather than risking an out-of-memory abort.
    TooLarge(String),

    /// The archive holds more items than one tree may: `max` of them, folders its
    /// paths imply and the root included (`raw::MAX_TREE_NODES`). Refused like
    /// [`Self::TooLarge`], and apart from it so Compress can say which limit a
    /// selection would run into.
    TooManyItems {
        /// The most the tree may hold.
        max: usize,
    },

    /// The archive's paths add up to more than `max` bytes (`raw::MAX_PATH_BYTES`),
    /// refused like [`Self::TooManyItems`].
    PathsTooLong {
        /// The most bytes the paths may take.
        max: usize,
    },

    /// No entry exists at the requested inner path.
    NotFound(String),

    /// The requested inner path resolves to a directory, not a readable file.
    IsADirectory(String),

    /// The requested inner path is a link, which has no bytes of its own: where it
    /// points is `ArchiveIndex::link_target`'s to say.
    IsALink(String),

    /// A later part of a multi-volume archive isn't beside the first one: the
    /// payload is the missing part's file name. A file whose headers start in
    /// that part would be silently absent from a partial listing, so the whole
    /// listing (or the read that needed the part) fails with it.
    MissingVolume(String),

    /// The underlying byte source failed (dead mount, read error, permission, a
    /// file that came up short of its size). A parent volume's typed error stays
    /// typed in the detail, so a log line marks its path.
    Io {
        /// What failed, typed where a volume said it.
        detail: ErrorDetail,
        /// The OS's error number when the source was a local read, so the listing
        /// and the viewer can classify it (a timeout retries) instead of calling
        /// every fault "damaged" (getcmdr/cmdr#1934).
        raw_os_error: Option<i32>,
    },
}

impl std::fmt::Display for ArchiveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write_plain(self, f)
    }
}

/// The one text behind `Display` and `LogError`: an entry's path inside the archive is marked.
impl ErrorLogText for ArchiveError {
    fn write_log_text(&self, out: &mut ErrorText<'_>) -> std::fmt::Result {
        use std::fmt::Write as _;
        match self {
            Self::NotAnArchive => out.write_str("not an archive of the expected format"),
            Self::Corrupt(msg) => write!(out, "corrupt archive: {msg}"),
            Self::Encrypted => out.write_str("archive entry is encrypted"),
            Self::WrongPassword => out.write_str("archive password is incorrect"),
            Self::Unsupported(msg) => write!(out, "unsupported archive feature: {msg}"),
            Self::TooLarge(msg) => write!(out, "archive is too large to browse: {msg}"),
            Self::TooManyItems { max } => write!(out, "archive exceeds the {max}-item limit"),
            Self::PathsTooLong { max } => write!(out, "archive's paths exceed the {max}-byte limit"),
            Self::NotFound(path) => {
                out.write_str("no such entry: ")?;
                out.value(LogPrivate::path(path))
            }
            Self::IsADirectory(path) => {
                out.write_str("entry is a directory: ")?;
                out.value(LogPrivate::dir_path(path))
            }
            Self::IsALink(path) => {
                out.write_str("entry is a link: ")?;
                out.value(LogPrivate::file_path(path))
            }
            Self::MissingVolume(name) => {
                out.write_str("a part of the archive is missing: ")?;
                out.value(LogPrivate::file_name(name))
            }
            Self::Io { detail, .. } => {
                out.write_str("archive I/O error: ")?;
                out.error(detail)
            }
        }
    }
}

// Manual: `Display` is `write_plain` over the `ErrorLogText` text, which `#[error]` can't express.
impl std::error::Error for ArchiveError {}

impl From<std::io::Error> for ArchiveError {
    fn from(err: std::io::Error) -> Self {
        // A short read at the end of the file surfaces as UnexpectedEof; that
        // means a truncated archive, not a live I/O fault, so classify it as
        // Corrupt rather than Io.
        // A decoder refusing a memory limit before allocating (the xz reader's
        // `new_mem_limit`) says so with `OutOfMemory`; one with an errno is the
        // system's (`ENOMEM` from a read), a fault. A decoder or the tar
        // parser refusing bytes its source delivered fine carries the
        // `DamagedStream` mark, whatever kind its author picked.
        if err.kind() == std::io::ErrorKind::UnexpectedEof {
            Self::Corrupt(err.to_string())
        } else if err.kind() == std::io::ErrorKind::OutOfMemory && err.raw_os_error().is_none() {
            Self::TooLarge(err.to_string())
        } else if DamagedStream::marks(&err) {
            Self::Corrupt(err.to_string())
        } else {
            Self::Io {
                detail: ErrorDetail::from_io(&err),
                raw_os_error: err.raw_os_error(),
            }
        }
    }
}

impl From<RcZipError> for ArchiveError {
    fn from(err: RcZipError) -> Self {
        match err {
            // The single most common "this isn't a zip" signal: the reader
            // scanned the tail and never found an EOCD signature.
            RcZipError::Format(FormatError::DirectoryEndSignatureNotFound) => Self::NotAnArchive,
            // Any other structural parse failure means a real-but-broken zip.
            RcZipError::Format(fmt) => Self::Corrupt(fmt.to_string()),
            // Unsupported / not-enabled compression method, or an LZMA variant
            // we don't decode.
            RcZipError::Unsupported(u) => Self::Unsupported(u.to_string()),
            // Bad text encoding in a name/comment: rare, treat as corrupt.
            RcZipError::Encoding(e) => Self::Corrupt(format!("{e:?}")),
            // Decompression failure (bad compressed bytes) shows up mid-read.
            RcZipError::Decompression { method, msg } => Self::Corrupt(format!("{method:?}: {msg}")),
            RcZipError::IO(io) => Self::from(io),
            RcZipError::UnknownSize => Self::Io {
                detail: "archive size could not be determined".into(),
                raw_os_error: None,
            },
        }
    }
}

#[cfg(test)]
#[path = "error_test.rs"]
mod tests;
