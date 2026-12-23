//! The password a fresh archive is encrypted with, the compress setting that
//! carries it in from the frontend, and what else a fresh compress writes with.
//!
//! ❗ **Inbound only, memory only.** [`ArchivePassword`] derives neither `Debug`
//! nor `Serialize`: its `Debug` prints `<redacted>`, so a `{:?}` on anything
//! holding one stays safe to log, and nothing can put it in an event, the
//! journal, or a retry recipe. The engine's copy sits in a `Zeroizing` buffer
//! that is wiped when the last clone drops (the op settling, or a queued op
//! cancelled). Only that copy: the IPC request body and the webview's strings
//! are freed unwiped, which no Rust type here can reach.
//! It is shared (`Arc`) because a compress cut off by a dropped share runs its
//! producer again from the plan, and every run needs it.

use std::fmt;
use std::fs::File;
use std::path::Path;
use std::sync::Arc;

use cmdr_archive::ArchiveIndex;
use serde::{Deserialize, Deserializer};
use zeroize::Zeroizing;

/// A non-empty archive password. ❌ Never logged, never serialized, never in
/// an event.
#[derive(Clone)]
pub struct ArchivePassword(Arc<Zeroizing<String>>);

impl ArchivePassword {
    /// Wraps `password`, or `None` when it is empty: an empty password would
    /// make an archive that only looks protected.
    pub fn new(password: String) -> Option<Self> {
        let password = Zeroizing::new(password);
        (!password.is_empty()).then(|| Self(Arc::new(password)))
    }

    /// The password text, for the writer that encrypts with it.
    pub fn expose(&self) -> &str {
        self.0.as_str()
    }
}

impl fmt::Debug for ArchivePassword {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ArchivePassword(<redacted>)")
    }
}

impl<'de> Deserialize<'de> for ArchivePassword {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::new(text).ok_or_else(|| serde::de::Error::custom("an archive password can't be empty"))
    }
}

/// On the wire it is a plain string.
impl specta::Type for ArchivePassword {
    fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
        <String as specta::Type>::definition(types)
    }
}

/// How a fresh archive is encrypted. Absent means not encrypted.
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields stay as they ship"
)]
pub struct CompressEncryption {
    /// Encrypts every entry with AES-256 (WinZip AES in a zip, 7-Zip's own in a 7z). Never empty.
    pub password: ArchivePassword,
    /// 7z only: also encrypts the header, so the archive can't even be listed
    /// without the password. A zip's names always stay readable.
    #[serde(default)]
    pub encrypt_filenames: bool,
}

/// What a fresh compress writes with, beyond its sources and destination.
// DEFAULT-OK: no level is level six and no encryption is a plain archive, exactly
// what a compress without these settings writes; it claims nothing about a disk.
#[derive(Debug, Clone, Default)]
pub(crate) struct CompressSettings {
    /// Which archive the compress writes, from the destination's name suffix.
    pub(crate) format: CompressFormat,
    /// Deflate level for a zip, LZMA2 preset for a 7z (both 1..=9); `None` is six.
    pub(crate) level: Option<i64>,
    /// `None` writes an unencrypted archive.
    pub(crate) encryption: Option<CompressEncryption>,
    /// The id of the volume the sources are on, when the compress remembers what
    /// it packed (`packed_originals.rs`); `None` keeps no record.
    pub(crate) remember_originals_on: Option<String>,
    /// What the finished archive may hold.
    pub(crate) read_limits: ReadLimits,
    /// How a zip finds what a Mac keeps beside a file's bytes.
    pub(crate) sidecars: SidecarReaders,
}

/// How a zip's producer reads the AppleDouble sidecar (tags, comments, resource forks) of an
/// item on this computer: off the disk, or a test's own, since only a Mac's disk has any.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SidecarReaders {
    /// Of a file being packed.
    pub(crate) of_file: fn(&File) -> Option<Vec<u8>>,
    /// Of the file or folder at a path.
    pub(crate) at: fn(&Path) -> Option<Vec<u8>>,
}

impl Default for SidecarReaders {
    fn default() -> Self {
        Self {
            of_file: cmdr_archive::mutator::local_file_sidecar,
            at: cmdr_archive::mutator::local_folder_sidecar,
        }
    }
}

/// What an archive may hold for Cmdr to open it afterwards: the reader's own limits, or a
/// test's smaller ones.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ReadLimits {
    /// Items, folders and the archive's root included.
    pub(crate) items: usize,
    /// The bytes the items' and folders' paths add up to.
    pub(crate) path_bytes: usize,
    /// The memory a 7z's header takes to parse.
    pub(crate) sevenz_header_bytes: usize,
}

// The reader's own constants, so the two can't drift apart.
impl Default for ReadLimits {
    fn default() -> Self {
        Self {
            items: ArchiveIndex::MAX_ITEMS,
            path_bytes: ArchiveIndex::MAX_PATH_BYTES,
            sevenz_header_bytes: ArchiveIndex::MAX_7Z_HEADER_BYTES,
        }
    }
}

impl CompressSettings {
    /// The password the producer encrypts with, if any.
    pub(crate) fn password(&self) -> Option<&ArchivePassword> {
        self.encryption.as_ref().map(|encryption| &encryption.password)
    }

    /// Whether a 7z's header is encrypted too, so even its names need the password.
    pub(crate) fn encrypts_filenames(&self) -> bool {
        self.format == CompressFormat::SevenZ && self.encryption.as_ref().is_some_and(|e| e.encrypt_filenames)
    }
}

/// The archive formats a fresh compress can write. Decided by the destination's
/// name suffix (`cmdr_archive::format_for_path`), the same rule the reader uses.
// DEFAULT-OK: a zip is what every compress wrote before 7z existed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum CompressFormat {
    #[default]
    Zip,
    SevenZ,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_never_prints_the_password() {
        let settings = CompressSettings {
            format: CompressFormat::Zip,
            level: Some(6),
            encryption: Some(CompressEncryption {
                password: ArchivePassword::new("test-secret-12345678".into()).expect("non-empty"),
                encrypt_filenames: false,
            }),
            remember_originals_on: None,
            ..CompressSettings::default()
        };
        let printed = format!("{settings:?}");
        assert!(!printed.contains("test-secret-12345678"), "{printed}");
        assert!(printed.contains("<redacted>"), "{printed}");
    }

    #[test]
    fn an_empty_password_is_refused() {
        assert!(ArchivePassword::new(String::new()).is_none());
        let parsed: Result<CompressEncryption, _> = serde_json::from_str(r#"{"password":""}"#);
        assert!(parsed.is_err());
    }

    #[test]
    fn the_wire_form_is_a_plain_string() {
        let parsed: CompressEncryption = serde_json::from_str(r#"{"password":"test-secret-1"}"#).expect("parses");
        assert_eq!(parsed.password.expose(), "test-secret-1");
    }
}
