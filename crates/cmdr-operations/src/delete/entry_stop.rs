//! Why one entry's delete stopped the operation, and what the delete reports for it.

use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::{Volume, VolumeError};

use super::super::transfer::volume::{PathRole, failed_path_text, map_failure_after_wait};
use super::super::transfer::volume_outage::LostConnection;
use super::super::types::WriteOperationError;

/// Why one entry's delete stopped the operation.
#[derive(Debug)]
pub(super) enum EntryStop {
    /// The person cancelled while the delete waited for the share.
    Cancelled,
    /// After a wait, the entry wasn't the one the walk listed. Left alone.
    Changed,
    /// The delete failed for good: refused, or the outage outlasted the wait
    /// (`lost` says what the wait learned about the connection).
    Failed {
        error: VolumeError,
        lost: Option<LostConnection>,
    },
    /// Something asked right before it went keeps it: a folder on its way that's a link by now, or
    /// a lock.
    Kept(WriteOperationError),
    /// Another entry ended the run, so this one didn't go, or not again. Nothing to report.
    RunOver,
}

impl EntryStop {
    /// The typed error the delete reports for this stop at `path` on `volume`.
    pub(super) fn into_error(self, path: &AppPath, volume: &dyn Volume) -> WriteOperationError {
        match self {
            Self::Kept(error) => error,
            Self::Cancelled | Self::RunOver => WriteOperationError::cancelled(),
            Self::Changed => WriteOperationError::ChangedWhileDisconnected {
                path: failed_path_text(path),
                volume_name: volume.name().to_owned(),
            },
            Self::Failed { error, lost } => map_failure_after_wait(path, PathRole::Source, error, lost),
        }
    }
}
