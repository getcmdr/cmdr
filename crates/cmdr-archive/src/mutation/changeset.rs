//! What an edit asks for ([`Changeset`]) and how it can fail
//! ([`MutationError`]): the vocabulary both the planner (`plan.rs`) and the
//! writer (`mutator.rs`) speak, kept here so the plan feeds the write one way.
//! Re-exported from `mutator`, where callers name them.

use cmdr_fs::log_error::{ErrorLogText, ErrorText, write_plain};
use cmdr_fs::log_private::LogPrivate;
use std::collections::HashMap;
use std::io;
use std::path::PathBuf;

use crate::read::QuarantineReason;

/// Where an added entry's bytes come from.
pub enum AddSource {
    /// Stream from a local file (a copy/move INTO the archive). Never whole-buffered.
    LocalPath(PathBuf),
    /// In-memory bytes: a mkfile (empty), or a small resident payload / test input.
    Bytes(Vec<u8>),
}

/// One file to add to the archive at `inner_path` (`/`-separated, archive-root-relative).
pub struct AddEntry {
    /// Where the entry lands, `/`-separated and relative to the archive root.
    pub inner_path: String,
    /// Where its bytes come from.
    pub source: AddSource,
}

/// A batch of changes applied to a zip in a single rewrite pass. Built by the
/// driver from a resolved transfer/mutation (conflicts already resolved), then
/// handed to `mutator::apply`, which is deterministic and conflict-free.
///
/// Ordering of application: retained entries (verbatim) first, then `mkdirs`,
/// then `adds`, except an archive-root `mimetype` add, which goes ahead of them
/// all (an EPUB or OpenDocument reader wants it first; `mutator.rs`). `deletes` and `renames` reshape the retained set (they never add
/// bytes). Inner paths are trimmed of surrounding slashes internally, so a
/// caller may pass `dir` or `/dir/` interchangeably.
#[derive(Default)]
pub struct Changeset {
    /// Files to add (compressed from their source). A mkfile is an add of empty `Bytes`.
    pub adds: Vec<AddEntry>,
    /// Explicit directory entries to create (`add_directory`).
    pub mkdirs: Vec<String>,
    /// The local folder a `mkdirs` entry is made from, by its inner path, when
    /// there is one (a copy INTO the archive): its xattrs ride an AppleDouble
    /// sidecar (see `mutator::local_folder_sidecar`). A mkdir with no entry here has
    /// no source to carry.
    pub mkdir_sources: HashMap<String, PathBuf>,
    /// Inner paths to drop, as the list shows them, like every path below that
    /// names an item of the zip: one the zip doesn't list fails the edit
    /// ([`MutationError::EntryNotFound`]). A directory target drops its whole subtree. A
    /// target the reader's tree shows as a FILE drops that entry alone, like a
    /// `replaced_files` one: what's stored beneath it was hidden from everyone,
    /// so it stays, and shows as a folder of that name afterwards.
    pub deletes: Vec<String>,
    /// `true` for a move out: a delete takes only the entries the reader's tree
    /// shows, by where it shows them, which are exactly the ones the extract
    /// wrote out. What the tree hides under a moved folder (a `..` component, a
    /// file under a file, a file at a folder's path) never landed anywhere, so
    /// it stays. `false` (an F8) takes a folder's stored subtree, less the files
    /// the pane says it doesn't list: those stay whatever the edit
    /// (`ArchiveIndex::leaves_out`, `pick.rs`).
    pub deletes_spare_hidden: bool,
    /// FILE entries an Overwrite replaces (with a folder or a file of the same
    /// name): each drops exactly the entry at that name, plus its own sidecar,
    /// ❌ never what's stored beneath it. A file holds nothing, so an entry
    /// named under one is one every reader hides; a replacing folder shows it
    /// (it merges like any folder's contents), and a replacing file keeps it as
    /// hidden as it was. Either way it's never deleted without anyone seeing
    /// it, which a `deletes` entry (the raw subtree) would do.
    pub replaced_files: Vec<String>,
    /// `(from, to)` inner-path renames. A directory target rewrites every descendant's prefix.
    pub renames: Vec<(String, String)>,
    /// Deflate level (1..=9) for NEWLY added entries; `None` = the `zip` crate
    /// default (level 6). Retained entries are raw-copied and unaffected. Set once
    /// per edit from the user's compression-level setting; see `add_entry_options`.
    pub compression_level: Option<i64>,
    /// `true` when the zip is a document or app package (`ArchiveFormat::Ooxml`: a
    /// `.docx`, `.epub`, `.jar`, …): the edit writes no `__MACOSX` sidecar, which
    /// the document's own reader would take for a part of it. The host sets it from
    /// the archive's format. `false` (a plain zip) keeps sidecars worth keeping.
    pub document: bool,
}

impl Changeset {
    /// Whether applying this would leave every entry as it is: nothing added, created, deleted,
    /// replaced, or renamed. A caller with one skips `mutator::apply`, which rewrites the archive
    /// whatever the changeset holds.
    pub fn is_empty(&self) -> bool {
        // Destructured whole, so a new kind of change has to be answered for here.
        let Self {
            adds,
            mkdirs,
            // Only says what a `mkdirs` entry is made from.
            mkdir_sources: _,
            deletes,
            replaced_files,
            renames,
            // How the changes are made, never one themselves.
            deletes_spare_hidden: _,
            compression_level: _,
            document: _,
        } = self;
        adds.is_empty() && mkdirs.is_empty() && deletes.is_empty() && replaced_files.is_empty() && renames.is_empty()
    }
}

/// Why an archive edit failed. Cancellation is a first-class, non-error outcome
/// (the temp is abandoned, the original is untouched); the rest are genuine
/// faults. Typed so the driver classifies without message matching.
#[derive(Debug)]
pub enum MutationError {
    /// The user cancelled: the temp was removed, the original is fully intact.
    Cancelled,
    /// Couldn't open the original archive for reading.
    OpenOriginal(io::Error),
    /// The `zip` crate rejected the original or a write into the temp.
    Zip(zip::result::ZipError),
    /// The zip at the path isn't provably the one the edit read any more: another
    /// app saved, moved, or deleted it meanwhile. It stays as it is, and the
    /// temp was removed.
    ChangedMeanwhile,
    /// The archive holds an encrypted entry the edit would have to keep, in a
    /// scheme the raw copy can't carry intact: PKWARE Strong Encryption, masked
    /// headers, or a time-checked ZipCrypto entry whose DOS time the `zip` crate
    /// couldn't parse. ZipCrypto and WinZip AES entries otherwise carry fine
    /// (`plan.rs`, `carries_its_encryption`). We refuse the whole edit rather
    /// than leave an entry no password opens. Deleting the entry is allowed (it
    /// isn't kept).
    EncryptedEntryRetained {
        /// The entry's inner path, so the host can name it.
        name: String,
    },
    /// Two entries share a name. The `zip` crate folds them into one (the later
    /// one's data), so a rewrite would silently drop the earlier copy, which
    /// the reader hides too but other tools may show. Refused before any temp
    /// exists, the original untouched.
    DuplicateEntryName {
        /// The shared name, as the reader shows it; `None` when the reader
        /// couldn't parse the archive to say which.
        name: Option<String>,
    },
    /// The edit would leave an entry under a FILE entry (`notes/a.txt` beside
    /// a file `notes`), which every reader, Cmdr's and `unzip` alike, drops, so
    /// the entry would be in the zip and nowhere to be seen. Refused before any
    /// temp exists, the original untouched. Only what the edit writes or
    /// renames is checked, so a zip that already holds such an entry stays
    /// editable. Names have no trailing slash.
    EntryUnderFile {
        /// The entry that would sit under the file.
        entry: String,
        /// The file entry it would sit under.
        file: String,
    },
    /// The edit would write an entry under a name the reader refuses (a macOS
    /// `..\notes.txt` reads as `../notes.txt`, or it's more than 256 folders deep),
    /// so it would be in the zip and nowhere to be seen. Refused before any temp
    /// exists, the original untouched.
    EntryNameRefused {
        /// The name the entry would take.
        name: String,
        /// Why the reader refuses it.
        reason: QuarantineReason,
    },
    /// The archive doesn't list an item the edit was asked to delete, rename, or
    /// replace: it changed since it was listed, or the path never was in it.
    /// Refused before any temp exists, the original untouched, even when the
    /// edit's other items are there: an edit does what was asked, or says that
    /// it couldn't.
    EntryNotFound {
        /// The missing item's inner path, as the edit named it.
        name: String,
    },
    /// An added entry's source bytes couldn't be read.
    ReadSource {
        /// Where the entry would have landed in the archive.
        inner_path: String,
        /// What the read failed with.
        source: io::Error,
    },
    /// Filesystem I/O on the temp (create, flush, fsync, rename).
    Io(io::Error),
}

impl std::fmt::Display for MutationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write_plain(self, f)
    }
}

/// The one text behind `Display` and `LogError`: an entry's path inside the archive is marked.
impl ErrorLogText for MutationError {
    fn write_log_text(&self, out: &mut ErrorText<'_>) -> std::fmt::Result {
        use std::fmt::Write as _;
        match self {
            MutationError::Cancelled => write!(out, "the archive edit was cancelled"),
            MutationError::OpenOriginal(e) => write!(out, "couldn't open the archive: {e}"),
            MutationError::ChangedMeanwhile => write!(out, "the archive changed while it was being edited"),
            MutationError::Zip(e) => write!(out, "the archive couldn't be rewritten: {e}"),
            MutationError::EncryptedEntryRetained { name } => {
                out.write_str("the archive can't be edited because it contains an encrypted entry ('")?;
                out.value(LogPrivate::path(name))?;
                out.write_str("')")
            }
            MutationError::DuplicateEntryName { name: Some(name) } => {
                out.write_str("the archive can't be edited because two of its entries are named '")?;
                out.value(LogPrivate::path(name))?;
                out.write_str("'")
            }
            MutationError::DuplicateEntryName { name: None } => {
                write!(
                    out,
                    "the archive can't be edited because two of its entries share a name"
                )
            }
            MutationError::EntryUnderFile { entry, file } => {
                out.write_str("the archive can't be edited because '")?;
                out.value(LogPrivate::path(entry))?;
                out.write_str("' would sit under the file '")?;
                out.value(LogPrivate::path(file))?;
                out.write_str("'")
            }
            MutationError::EntryNameRefused { name, reason } => {
                out.write_str("the archive can't be edited because no reader would show an entry named '")?;
                out.value(LogPrivate::path(name))?;
                write!(out, "' ({reason:?})")
            }
            MutationError::EntryNotFound { name } => {
                out.write_str("the archive can't be edited because it doesn't list '")?;
                out.value(LogPrivate::path(name))?;
                out.write_str("'")
            }
            MutationError::ReadSource { inner_path, source } => {
                out.write_str("couldn't read the source for '")?;
                out.value(LogPrivate::path(inner_path))?;
                write!(out, "': {source}")
            }
            MutationError::Io(e) => write!(out, "couldn't write the new archive: {e}"),
        }
    }
}

// Manual: `Display` is `write_plain` over the `ErrorLogText` text, which `#[error]` can't express,
// and a derive would turn `ReadSource`'s `source` field into a `source()` its `Display` already prints.
impl std::error::Error for MutationError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changeset_is_empty_only_when_it_changes_no_entry() {
        let settings_only = Changeset {
            compression_level: Some(9),
            document: true,
            deletes_spare_hidden: true,
            ..Changeset::default()
        };
        assert!(settings_only.is_empty());

        let name = || vec!["a".to_string()];
        for (what, changes) in [
            (
                "an add",
                Changeset {
                    adds: vec![AddEntry {
                        inner_path: "a".to_string(),
                        source: AddSource::Bytes(Vec::new()),
                    }],
                    ..Changeset::default()
                },
            ),
            (
                "a folder",
                Changeset {
                    mkdirs: name(),
                    ..Changeset::default()
                },
            ),
            (
                "a delete",
                Changeset {
                    deletes: name(),
                    ..Changeset::default()
                },
            ),
            (
                "a replaced file",
                Changeset {
                    replaced_files: name(),
                    ..Changeset::default()
                },
            ),
            (
                "a rename",
                Changeset {
                    renames: vec![("a".to_string(), "b".to_string())],
                    ..Changeset::default()
                },
            ),
        ] {
            assert!(!changes.is_empty(), "{what}");
        }
    }
}
