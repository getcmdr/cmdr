//! Bringing one file home between two of this computer's own drives: the local engine's copy step,
//! which the move itself ran. ❗ The volume engine's write is for a file that comes from elsewhere: it
//! passes the mode through the umask, and carries no other program's data streams (Windows, #2423).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::{Volume, VolumeError};
use tokio::sync::Notify;

use super::super::super::overwrite::PostLanding;
use super::super::super::state::WriteOperationState;
use super::super::super::types::WriteOperationError;
use super::super::super::wire_paths::local_file;
use super::super::copy_strategy::copy_file_with_strategy;
use super::move_file::OnFileProgress;

/// Both ends of a file's way home, on this computer's disks.
pub(super) struct NativeEnds {
    from: PathBuf,
    to: PathBuf,
}

impl NativeEnds {
    /// `None` unless both volumes are local ones.
    pub(super) fn of(from: (&dyn Volume, &AppPath), to: (&dyn Volume, &AppPath)) -> Option<Self> {
        Some(Self {
            from: local_file(from.0, from.1)?,
            to: local_file(to.0, to.1)?,
        })
    }

    /// Copies the file whole, onto a name that's free, with everything it wears. `Ok(true)`: the drive
    /// refused its bytes as they landed.
    ///
    /// ❗ What landed is owed a flush by the OPERATION's barriers, ❌ not the volume's:
    /// [`flush_landed_natively`](super::move_file::flush_landed_natively).
    ///
    /// Asks the operation itself whether to stop or park, between chunks, so a `Break` from
    /// `on_file_progress` has nothing to add.
    pub(super) async fn land(
        self,
        state: &Arc<WriteOperationState>,
        on_file_progress: OnFileProgress<'_>,
    ) -> Result<bool, VolumeError> {
        let Self { from, to } = self;
        let written = Arc::new((AtomicU64::new(0), Notify::new()));
        let (telling, copying_under) = (Arc::clone(&written), Arc::clone(state));
        let mut copying = state.scope().host().runtime().spawn_blocking(move || {
            let state = copying_under;
            let tell = |bytes: u64, _total: u64| {
                telling.0.store(bytes, Ordering::Relaxed);
                telling.1.notify_one();
            };
            let dest = state.scope().host().announce(&to);
            let copied = copy_file_with_strategy(&state, &from, dest, false, PostLanding::Apply, Some(&tell))?;
            if let Some(folder) = to.parent() {
                state.barriers.owe_dir(folder);
            }
            // A mechanism whose bytes no barrier knows of yet (Linux' kernel copy).
            let refused = match copied.data_covered {
                true => None,
                false => state.barriers.hand_over(&to).err(),
            };
            Ok(refused.is_some_and(|error| !cmdr_fs::durable::is_sync_unsupported(&error)))
        });
        loop {
            tokio::select! {
                biased;
                ended = &mut copying => {
                    return match ended {
                        Ok(landed) => landed.map_err(as_the_volume_says),
                        Err(gone) => Err(VolumeError::IoError {
                            message: format!("the copy's thread ended early: {gone}").into(),
                            raw_os_error: None,
                        }),
                    };
                }
                () = written.1.notified() => {
                    // allowed-discarded-outcome: the copy asks the operation about a stop itself
                    let _ = on_file_progress(written.0.load(Ordering::Relaxed).into());
                }
            }
        }
    }
}

/// `error` in the words the undo's planner sorts by: a stop, a name that's taken, a file that's gone or
/// held by something else, and any other refusal.
fn as_the_volume_says(error: WriteOperationError) -> VolumeError {
    match error {
        WriteOperationError::Cancelled { message } => VolumeError::Cancelled(message),
        WriteOperationError::DestinationExists { path, .. } => VolumeError::AlreadyExists(path),
        WriteOperationError::SourceNotFound { path, .. } => VolumeError::NotFound(path),
        WriteOperationError::FileInUse { path, .. } => VolumeError::FileInUse(path),
        WriteOperationError::DeletePending { path, .. } => VolumeError::DeletePending(path),
        other => VolumeError::IoError {
            message: format!("{:?}", other.log_detail()).into(),
            raw_os_error: None,
        },
    }
}
