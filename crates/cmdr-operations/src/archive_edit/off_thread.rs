//! Work that takes seconds before a compress writes anything: off the shared threads, and nobody
//! waits for it after a cancel (#2309).

use std::sync::Arc;

use cmdr_fs::app_path::AppPath;
use tokio_util::sync::CancellationToken;

use super::super::state::WriteOperationState;
use super::super::types::WriteOperationError;
use super::edit_error::EditError;
use crate::transfer::volume::failed_path_text;

/// Runs `job` on the blocking pool. A cancel answers at once: nothing is written yet, so the job
/// finishes by itself and its answer is thrown away. The job gets the cancel too, and looks at
/// it now and then, so it doesn't work on for nobody. ❗ What it answers after a cancel may be
/// anything.
pub(super) async fn off_thread<T: Send + 'static>(
    state: &Arc<WriteOperationState>,
    archive_path: &AppPath,
    job: impl FnOnce(&CancellationToken) -> T + Send + 'static,
) -> Result<T, EditError> {
    let cancel = state.backend_cancel.clone();
    let working = {
        let cancel = cancel.clone();
        state.scope().host().runtime().spawn_blocking(move || job(&cancel))
    };
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(EditError::Cancelled),
        done = working => done.map_err(|error| {
            EditError::Op(WriteOperationError::IoError {
                path: failed_path_text(archive_path),
                message: error.to_string().into(),
            })
        }),
    }
}

#[cfg(test)]
#[path = "off_thread_tests.rs"]
mod tests;
