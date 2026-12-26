//! What an extract is asked to do, and what looking at an archive first says.

use serde::{Deserialize, Serialize};

/// Where an extract puts what the archive holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ExtractLanding {
    /// One folder per archive: its only top-level folder as it is, or a new folder named after the
    /// archive. A taken name counts up ("photos (1)"), so it never merges into what's there.
    OwnFolder,
    /// Its top level straight into the destination, clashes settled by the conflict policy.
    Loose,
}

/// What reading an archive's top level found (`examine_archive`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ArchiveExamination {
    /// It can be extracted.
    Ready {
        /// The folder `ownFolder` lands it in, before a taken name counts up.
        folder: String,
        /// Whether `folder` is the archive's own only top-level folder.
        has_own_folder: bool,
        /// How many files and links it holds, however deep.
        files: u64,
        /// The unpacked size, `null` when the format doesn't record it.
        bytes: Option<u64>,
        /// Entries with names Cmdr can't use, which stay in the archive wherever the rest lands.
        left_out: u64,
    },
    /// It holds nothing to extract.
    Empty,
    /// Not even its names read without the password.
    Locked,
    /// Its bytes aren't an archive's, whatever its name says.
    NotAnArchive,
    /// It's an archive, and it's damaged, incomplete, too large, or in a form Cmdr can't read.
    Unreadable,
    /// Not known: reading it would fetch the whole file from a server (a compressed tar), it took
    /// too long, or its drive didn't answer. The extract finds out when it starts.
    Unknown,
}
