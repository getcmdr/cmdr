//! Apply (Start): renames the session's rows that are `Ready` NOW, if they're
//! exactly the ones the user's preview showed (`MultiRename::prepare`), through the
//! bulk-rename executor Ask Cmdr uses (`start_renames`): chains, swaps, and
//! case-only renames, a fingerprint recheck before each step, every step
//! journaled, so the operation log's undo reverses it. Where the rename lands
//! (read-only route, local disk, a volume) is the host's answer.

use std::sync::Arc;
use std::time::Duration;

use futures_util::stream::{self, StreamExt};

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::deadline::{Deadline, blocking_typed_result_with_timeout_on, timeout_detached_within};
use cmdr_fs::volume::Volume;
use cmdr_operation_log::types::Initiator;
use cmdr_operations::{BulkRenameRow, OperationEventSink, SourceFingerprint};

use crate::error::MultiRenameError;
use crate::host::RenamePlace;
use crate::plan::PreviewRow;
use crate::rule_kinds::rule_tokens;
use crate::session::{MultiRename, Prepared};

pub use crate::started::MultiRenameStarted;

/// How long apply waits for the remote fingerprints, at least (a volume with a
/// live session gets more, see `MultiRenameHost::io_budget`).
const REMOTE_FINGERPRINT_TIMEOUT: Duration = Duration::from_secs(30);

/// How many remote fingerprints apply reads at once, like `start_renames` asks
/// `Volume::rename_work` (`RENAME_WORK_CONCURRENCY`).
const FINGERPRINT_CONCURRENCY: usize = 8;

/// The deadline of each of apply's blocking steps: the proof, and the local fingerprints.
const BLOCKING_STEP_TIMEOUT: Duration = Duration::from_secs(5);

/// The executor's row for `row`, its two names joined onto `folder` typed
/// (`BulkRenameRow::in_folder`). A name the folder can't hold as one name never gets
/// here (the preview's status checks refuse it), so one that does is the worker's
/// failure, ❌ never a dropped row.
fn bulk_row(
    folder: &AppPath,
    row: &PreviewRow,
    expected_fingerprint: SourceFingerprint,
) -> Result<BulkRenameRow, MultiRenameError> {
    BulkRenameRow::in_folder(
        row.row.to_string(),
        folder,
        (&row.old_name, &row.new_name),
        expected_fingerprint,
    )
    .map_err(|why| not_one_name(row, why))
}

/// [`bulk_row`]'s failure for a name `folder` can't hold as one name.
fn not_one_name(row: &PreviewRow, why: cmdr_fs::validation::ValidationError) -> MultiRenameError {
    MultiRenameError::Internal {
        detail: format!("row {} isn't one name in its folder: {why:?}", row.row),
    }
}

/// Each ready row's source, fingerprinted through `volume` by its app path, several at
/// once under one deadline. A row whose file vanished since the preview is left out,
/// not failed.
async fn remote_rows(
    volume: Arc<dyn Volume>,
    budget: Duration,
    folder: AppPathBuf,
    ready: Vec<PreviewRow>,
) -> Result<Vec<BulkRenameRow>, MultiRenameError> {
    let deadline = Deadline::new(budget);
    timeout_detached_within(
        &deadline,
        || MultiRenameError::TimedOut,
        |detail| MultiRenameError::Internal { detail },
        async move {
            let captured: Vec<Option<Result<BulkRenameRow, MultiRenameError>>> = stream::iter(ready)
                .map(|row| {
                    let volume = Arc::clone(&volume);
                    let folder = folder.clone();
                    async move {
                        let source = match BulkRenameRow::source_in(&folder, &row.old_name) {
                            Ok(source) => source,
                            Err(why) => return Some(Err(not_one_name(&row, why))),
                        };
                        SourceFingerprint::read_remote(volume.as_ref(), &source)
                            .await
                            .ok()
                            .map(|fingerprint| bulk_row(&folder, &row, fingerprint))
                    }
                })
                .buffered(FINGERPRINT_CONCURRENCY)
                .collect()
                .await;
            captured.into_iter().flatten().collect()
        },
    )
    .await
}

impl MultiRename {
    /// Renames the rows preview `preview_id` showed as ready, if they're still
    /// exactly that. Returns once the operation has started; progress, the queue,
    /// and Undo follow it by its id.
    ///
    /// Every apply, refused or started, reports once to the host
    /// ([`MultiRenameHost::rename_applied`](crate::MultiRenameHost::rename_applied)),
    /// from here: the one exit every caller (the sheet, the MCP tool) passes.
    pub async fn apply(
        &self,
        events: Arc<dyn OperationEventSink>,
        session_id: String,
        preview_id: u64,
    ) -> Result<MultiRenameStarted, MultiRenameError> {
        let rules = self
            .spec_of(&session_id, preview_id)
            .map(|spec| rule_tokens(&spec))
            .unwrap_or_default();
        let result = self.apply_inner(events, session_id, preview_id).await;
        self.host().rename_applied(&rules, &result);
        result
    }

    async fn apply_inner(
        &self,
        events: Arc<dyn OperationEventSink>,
        session_id: String,
        preview_id: u64,
    ) -> Result<MultiRenameStarted, MultiRenameError> {
        // Off the caller's thread: the listing lookup and a mask and regex per row.
        let engine = self.clone();
        let prepared = blocking_typed_result_with_timeout_on(
            self.runtime(),
            BLOCKING_STEP_TIMEOUT,
            || MultiRenameError::TimedOut,
            |detail| MultiRenameError::Internal { detail },
            move || engine.prepare(&session_id, preview_id),
        )
        .await?;

        // An archive or a `.git` portal serves its folder read-only. A ROW of a repo's
        // `.git/` listing can be the portal's too: its `worktrees` and `branches` rows
        // stand in for git's real folders at the same path, which the batch would rename.
        let place = self
            .host()
            .rename_place(&prepared.volume_id, &prepared.folder, &prepared.ready)
            .await;

        let Prepared {
            volume_id,
            folder,
            ready,
        } = prepared;
        let bulk: Vec<BulkRenameRow> = match place {
            RenamePlace::ReadOnly(place) => return Err(MultiRenameError::ReadOnly { place }),
            RenamePlace::NotConnected => return Err(MultiRenameError::NotConnected { volume_id }),
            RenamePlace::LocalDisk => {
                blocking_typed_result_with_timeout_on(
                    self.runtime(),
                    BLOCKING_STEP_TIMEOUT,
                    || MultiRenameError::TimedOut,
                    |detail| MultiRenameError::Internal { detail },
                    move || {
                        // The local disk's folder: the one crossing to the OS, where each
                        // row's file is fingerprinted. A folder with no native spelling has no row here.
                        let Some(dir) = folder.native_if_any() else {
                            return Ok(Vec::new());
                        };
                        // A row whose file vanished since the preview is left out, not failed.
                        ready
                            .iter()
                            .filter_map(|row| {
                                SourceFingerprint::capture_local(&dir.join(&row.old_name))
                                    .map(|fingerprint| bulk_row(&folder, row, fingerprint))
                            })
                            .collect()
                    },
                )
                .await?
            }
            RenamePlace::Volume(volume) => {
                let budget = self.host().io_budget(&volume_id, REMOTE_FINGERPRINT_TIMEOUT);
                remote_rows(volume, budget, folder, ready).await?
            }
        };
        if bulk.is_empty() {
            return Err(MultiRenameError::NothingToRename);
        }
        let rows = bulk.len();
        let engine = self.host().operations()?;
        let started = engine
            .start_renames(events, volume_id, bulk, Initiator::User, None)
            .await
            .map_err(|reason| MultiRenameError::CouldntStart { reason })?;
        Ok(MultiRenameStarted {
            operation_id: started.operation.operation_id,
            renaming: rows.saturating_sub(started.swaps_left_out),
            swaps_left_out: started.swaps_left_out,
        })
    }
}
