//! What one file's write reports once it landed at its final name: its bytes
//! and the landed modified time the write promised for that name. A leaf both
//! `stream_pipe.rs` and `server_side_copy.rs` speak, so neither imports the
//! other for it; `sequential_extract.rs` asks [`landed_at_final_name`] too.

use cmdr_fs::app_path::AppPath;

use cmdr_fs::volume::{LandedModified, StreamWritten, Volume};

use crate::state::WriteOperationState;

/// A file `stream_pipe_file` (or a server-side copy) landed at its final name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PipedFile {
    /// The bytes it holds.
    pub(super) bytes: u64,
    /// Its modified time as `get_metadata` answers it, when the write that
    /// landed it reported one for the final name ([`landed_at_final_name`]).
    /// A landing settled after the fact (a lost reply, a cut-off rename) is
    /// `Unknown`: the operation log reads those back.
    pub(super) landed: LandedModified,
    /// The source's modified time (Unix seconds), as the read its bytes came off reported
    /// it, or the server that copied it: what `get_metadata` answers for the source, until
    /// someone saves it again. The operation log records it, so an undo can tell.
    pub(super) source_modified: Option<u64>,
    /// The drive refused its bytes ([`StreamWritten::is_unsynced`](cmdr_fs::volume::StreamWritten::is_unsynced)).
    pub(super) unsynced: bool,
}

impl PipedFile {
    /// `bytes` landed off a source dated `source_modified`, with no landed time reported.
    pub(super) const fn unreported(bytes: u64, source_modified: Option<u64>) -> Self {
        Self {
            bytes,
            landed: LandedModified::Unknown,
            source_modified,
            unsynced: false,
        }
    }

    /// The same file, its source dated `listed` when nothing nearer to the bytes dated it.
    /// ❗ The listing comes second: it can be older than the version the copy read (a
    /// preview's, a share that lists a changed file at its old date), and an S3 listing
    /// dates a file by its upload, which a stat never answers.
    #[must_use]
    pub(super) fn or_listed_at(mut self, listed: Option<u64>) -> Self {
        self.source_modified = self.source_modified.or(listed);
        self
    }
}

/// The landed time `written` reported, for the file at `final_name`: it holds
/// only when the write went to that name. A staged write's time is its temp's,
/// and the landing rename after it isn't promised to keep it.
pub(super) fn landed_at_final_name(
    written: &StreamWritten,
    wrote_to: &AppPath,
    final_name: &AppPath,
) -> LandedModified {
    if wrote_to == final_name {
        written.landed_modified()
    } else {
        LandedModified::Unknown
    }
}

/// `at` in whole Unix seconds, the way every backend's `modified_at` counts them.
pub(super) fn unix_seconds(at: Option<std::time::SystemTime>) -> Option<u64> {
    at?.duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|since| since.as_secs())
}

/// The source's listed date, for a copy with no stream to read one off
/// ([`PipedFile::or_listed_at`]). A source nobody listed (a preview with no per-source data)
/// is asked here, before the server copies it, and only for a copy that journals.
pub(super) async fn listed_date(
    state: &WriteOperationState,
    source_volume: &dyn Volume,
    source: &AppPath,
    listed: Option<u64>,
    dest_volume: &dyn Volume,
) -> Option<u64> {
    if listed.is_some() || state.scope().journal().is_none() || !dest_volume.may_copy_on_server_from(source_volume) {
        return listed;
    }
    source_volume.get_metadata(source).await.ok()?.modified_at
}
