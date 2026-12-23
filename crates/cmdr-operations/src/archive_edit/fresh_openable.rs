//! Whether Cmdr could open the archive a compress is about to make, asked before a byte is
//! packed (`fresh_validate.rs` holds the checks themselves).
//!
//! Near the reader's limits the checks take seconds and a gigabyte, so they run off the shared
//! threads, and a cancel ends the operation without waiting for them ([`off_thread`]).

use std::sync::Arc;

use cmdr_fs::app_path::AppPath;
use tokio_util::sync::CancellationToken;

use super::super::state::WriteOperationState;
use super::super::types::{CompressSettings, WriteOperationError};
use super::edit_error::EditError;
use super::fresh_plan::FreshPlan;
use super::fresh_validate::{ExpectedIndex, check_entry_names, check_readable_size};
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

/// Refuses a plan whose archive Cmdr couldn't open or would show with a name missing, and
/// answers with what the finished archive has to read back as.
pub(super) async fn check_plan(
    plan: &Arc<FreshPlan>,
    settings: &CompressSettings,
    state: &Arc<WriteOperationState>,
    archive_path: &AppPath,
) -> Result<ExpectedIndex, EditError> {
    let (format, limits) = (settings.format, settings.read_limits);
    let plan = Arc::clone(plan);
    off_thread(state, archive_path, move |cancel| {
        // The size first: names would be checked again on the smaller selection anyway.
        check_readable_size(&plan, format, limits, cancel)?;
        check_entry_names(&plan, cancel)?;
        Ok(ExpectedIndex::of_plan(&plan, cancel))
    })
    .await?
    .map_err(EditError::Op)
}
