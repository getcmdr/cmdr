//! Change attributes: the dialog's read (the selected items' attributes, summarized: the engine's
//! `cmdr_operations::AttributesSummary` plus the listing's owner and group,
//! `crate::file_system::attributes_overview`) and the confirmed change's start. Thin.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use cmdr_fs::deadline::{blocking_typed_result_with_timeout, timeout_detached_typed};
use cmdr_listing::{ListingId, ListingLookupError, PaneSelection};
use cmdr_operation_log::types::Initiator;
use cmdr_operations::{AttributesConfig, OperationEventSink, WriteOperationError, WriteOperationStartResult};
use serde::Serialize;
use tokio::time::Duration;
use tokio_util::sync::CancellationToken;

use crate::commands::wire_path;
use crate::file_system::attributes_change::AttributeChangeRequest;
use crate::file_system::attributes_overview::AttributesOverview;
use crate::ignore_poison::IgnorePoison;
use crate::listing_host::listings;
use crate::operations_host::{TauriEventSink, operations, refuse_not_installed};

/// Why the dialog got no summary. Each is worded by the frontend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type, thiserror::Error)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum AttributesSummaryError {
    /// The pane's rows aren't the revision the rows were read at (`changed`: the press re-reads
    /// them and asks again), or the listing closed (`gone`).
    #[error("the selection moved: {error}")]
    Listing {
        /// The listing's own refusal.
        error: ListingLookupError,
    },
    /// The volume isn't there any more, or the engine isn't up yet.
    #[error("the volume isn't available")]
    VolumeGone,
    /// The reads took longer than the dialog waits.
    #[error("the read timed out")]
    TimedOut,
    /// The dialog closed (`cancel_attributes_summary`) before the reads ended.
    #[error("cancelled")]
    Cancelled,
    /// The read's task ended without an answer (a panic, reported by the hook).
    #[error("the read stopped: {detail}")]
    Internal {
        /// What the runtime said.
        detail: String,
    },
}

/// The selection's rows become entries on the blocking pool: ⌘A over 200,000 rows is a
/// copy of each.
const SELECTION_TIMEOUT: Duration = Duration::from_secs(2);

/// One read per top-level item, several at once: a big selection on a NAS takes a while, and
/// the dialog shows a spinner meanwhile. The recursive-scan tier.
const SUMMARY_TIMEOUT: Duration = Duration::from_secs(30);

/// The reads in flight, by the dialog's request id, so closing the dialog stops them.
static IN_FLIGHT: LazyLock<Mutex<HashMap<String, CancellationToken>>> = LazyLock::new(Mutex::default);

/// The Change attributes dialog's summary of the pane's selection: `selection` in backend
/// rows of `listing_id` (its shorter shape, never expanded on the wire), read at
/// `expected_sequence` on `volume_id`. Top-level items only, links counted and never read
/// through. `request_id` names the read for `cancel_attributes_summary`.
#[tauri::command]
#[specta::specta]
pub async fn get_attributes_summary(
    listing_id: String,
    include_hidden: bool,
    selection: PaneSelection,
    expected_sequence: u64,
    volume_id: String,
    request_id: String,
) -> Result<AttributesOverview, AttributesSummaryError> {
    let engine = operations().map_err(|_| AttributesSummaryError::VolumeGone)?;
    let entries = blocking_typed_result_with_timeout(
        SELECTION_TIMEOUT,
        || AttributesSummaryError::TimedOut,
        |detail| AttributesSummaryError::Internal { detail },
        move || {
            let rows = selection.normalized().to_indices();
            listings()
                .selection_entries(
                    &ListingId::from_wire(listing_id),
                    include_hidden,
                    &rows,
                    expected_sequence,
                )
                .map_err(|error| AttributesSummaryError::Listing { error })
        },
    )
    .await?;
    let paths = entries.iter().map(|entry| entry.path.clone()).collect();

    let cancel = CancellationToken::new();
    IN_FLIGHT
        .lock_ignore_poison()
        .insert(request_id.clone(), cancel.clone());
    let reading = cancel.clone();
    let summary = timeout_detached_typed(
        SUMMARY_TIMEOUT,
        || AttributesSummaryError::TimedOut,
        |detail| AttributesSummaryError::Internal { detail },
        async move {
            engine
                .attributes_summary(&volume_id, paths, &reading)
                .await
                .ok_or(if reading.is_cancelled() {
                    AttributesSummaryError::Cancelled
                } else {
                    AttributesSummaryError::VolumeGone
                })
        },
    )
    .await;
    // A read past its deadline runs on detached: stop it, nobody's listening.
    cancel.cancel();
    IN_FLIGHT.lock_ignore_poison().remove(&request_id);
    Ok(AttributesOverview::of(summary?, &entries))
}

/// Stops the summary read `request_id` (the dialog closed). An unknown id is a no-op: the
/// read had already ended.
#[tauri::command]
#[specta::specta]
pub fn cancel_attributes_summary(request_id: String) {
    if let Some(cancel) = IN_FLIGHT.lock_ignore_poison().remove(&request_id) {
        cancel.cancel();
    }
}

/// Starts a Change attributes operation on `sources` (the pane's items on `volume_id`): the
/// confirmed `request` lands on each, and with `request.inside` on what's inside the selected
/// folders. Queued on the volume's lane and journaled, so History undoes it. An item where
/// nothing can change is a counted skip; a selection where none can refuses, typed.
#[tauri::command]
#[specta::specta]
pub async fn change_attributes(
    app: tauri::AppHandle,
    volume_id: String,
    sources: Vec<String>,
    request: AttributeChangeRequest,
    progress_interval_ms: u64,
    initiator: Initiator,
) -> Result<WriteOperationStartResult, WriteOperationError> {
    let engine = operations().map_err(refuse_not_installed)?;
    // Read at the command edge: a `..` from a pane row refuses the whole change.
    let sources = wire_path::start_paths(sources.iter().map(String::as_str))?;
    let config = AttributesConfig {
        change: request.change(),
        inside: request.inside(),
        progress_interval_ms,
    };
    let events: Arc<dyn OperationEventSink> = Arc::new(TauriEventSink::new(app));
    engine
        .start_change_attributes(events, volume_id, sources, config, initiator)
        .await
}
