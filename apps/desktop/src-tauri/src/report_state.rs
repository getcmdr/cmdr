//! What an error report says about the app's state: both panes, the volumes, the newest listing
//! failures, and the work in progress. `error_reporter` asks through a provider and names none of
//! these stores; `lib.rs` connects the two.
//!
//! ❗ Everything here is raw, names and paths included. It stays in this process until
//! `error_reporter` transforms it with the report's own redaction context
//! (`error_reporter/DETAILS.md` § State snapshot at error time). It clones typed in-memory facts,
//! and logs and writes nothing.

use cmdr_fs::volume::friendly_error::ListingErrorReason;
use cmdr_operation_log::types::OperationId;
use cmdr_operations::{OperationSnapshot, OperationStatus};
use jiff::Timestamp;
use tauri::{AppHandle, Manager, Runtime};

use crate::error_reporter::state_history::{
    EntryRole, PaneSide, PaneSortField, PaneSortOrder, PaneView, RawEntryIdentity, RawListingFailure,
    RawOperationSnapshot, RawPaneSnapshot, RawVolumeSnapshot, ReportConnectionState, ReportDeviceReadiness,
    ReportState, StateNow,
};
use crate::volume_registry::get_volume_manager;
use cmdr_tools::resources::volumes::{VolumeSummary, snapshot_volumes};
use cmdr_ui_state::PaneStateStore;
use cmdr_ui_state::listing_errors::{self, RecentListingError};
use cmdr_ui_state::pane_state::PaneState;

/// The newest listing failures each capture keeps (the MCP ring holds 20).
const LISTING_FAILURES_PER_CAPTURE: usize = 5;

/// The provider over `app`, for `error_reporter::set_state_provider`.
pub(crate) fn for_app<R: Runtime>(app: &AppHandle<R>) -> impl Fn() -> StateNow + Send + Sync + 'static + use<R> {
    let app = app.clone();
    move || {
        let app = app.clone();
        Box::pin(async move {
            // The same volume pipeline `cmdr://state` reads, timeout-guarded inside, so a hung
            // mount can't wedge the report.
            let volumes = snapshot_volumes().await;
            capture(&app, Timestamp::now(), &volumes)
        })
    }
}

fn capture<R: Runtime>(app: &AppHandle<R>, captured_at: Timestamp, volumes: &[VolumeSummary]) -> Option<ReportState> {
    let store = app.try_state::<PaneStateStore>()?;
    let left = store.get_left();
    let right = store.get_right();
    let listing_errors = listing_errors::snapshot();
    Some(ReportState {
        captured_at,
        generation: store.get_generation(),
        focused: PaneSide::parse(&store.get_focused_pane()),
        show_hidden: left.show_hidden,
        panes: vec![
            capture_pane(PaneSide::Left, &left),
            capture_pane(PaneSide::Right, &right),
        ],
        operations: capture_operations(),
        volumes: volumes.iter().map(capture_volume).collect(),
        recent_listing_error_count: listing_errors.len(),
        recent_listing_failures: listing_errors
            .iter()
            .rev()
            .take(LISTING_FAILURES_PER_CAPTURE)
            .rev()
            .map(capture_listing_failure)
            .collect(),
    })
}

fn capture_volume(volume: &VolumeSummary) -> RawVolumeSnapshot {
    RawVolumeSnapshot {
        id: volume.id.clone(),
        name: volume.name.clone(),
        kind: Some(volume.kind.into()),
        connection: volume.connection_state.and_then(ReportConnectionState::from_token),
        readiness: volume.device_readiness.and_then(ReportDeviceReadiness::from_token),
    }
}

/// One listing failure, minus its raw message: the typed reason and category say what the
/// user saw, and the message can quote OS prose the typed fields already classify.
pub(crate) fn capture_listing_failure(failure: &RecentListingError) -> RawListingFailure {
    let backend = get_volume_manager()
        .get(&failure.volume_id)
        .map(|volume| volume.backend_kind().into());
    RawListingFailure {
        at: i64::try_from(failure.at_unix_ms)
            .ok()
            .and_then(|ms| Timestamp::from_millisecond(ms).ok()),
        volume_id: failure.volume_id.clone(),
        backend,
        reason: failure.reason.as_ref().and_then(reason_token),
        category: failure.category,
        path: failure.path.clone(),
    }
}

/// The serde tag of a listing reason (`permissionDenied`, `connectionTimedOutErrno`, …): the
/// variant alone, never its fields, which can carry the path.
fn reason_token(reason: &ListingErrorReason) -> Option<String> {
    serde_json::to_value(reason)
        .ok()?
        .get("reason")?
        .as_str()
        .map(str::to_string)
}

pub(crate) fn capture_pane(side: PaneSide, pane: &PaneState) -> RawPaneSnapshot {
    let volume = pane.volume_id.as_ref().and_then(|id| get_volume_manager().get(id));
    let cursor = pane
        .cursor_index
        .checked_sub(pane.loaded_start)
        .and_then(|index| pane.files.get(index))
        .map(|entry| RawEntryIdentity {
            name: entry.name.clone(),
            path: entry.path.clone(),
            role: if entry.is_directory {
                EntryRole::Folder
            } else {
                EntryRole::File
            },
        });
    // Only the loaded window's rows have a kind here, so only they're counted.
    let (selected_files, selected_folders) = pane
        .selection
        .iter_within(pane.loaded_start, pane.loaded_start + pane.files.len())
        .filter_map(|index| pane.files.get(index - pane.loaded_start))
        .fold((0usize, 0usize), |(files, folders), entry| {
            if entry.is_directory {
                (files, folders + 1)
            } else {
                (files + 1, folders)
            }
        });
    RawPaneSnapshot {
        side,
        path: pane.path.clone(),
        volume_id: pane.volume_id.clone(),
        volume_name: pane.volume_name.clone(),
        backend: volume.as_ref().map(|volume| volume.backend_kind().into()),
        connection: volume.and_then(|volume| volume.connection_state()).map(Into::into),
        view: PaneView::parse(&pane.view_mode),
        sort_field: PaneSortField::parse(&pane.sort_field),
        sort_order: PaneSortOrder::parse(&pane.sort_order),
        total_files: pane.total_files,
        loaded_count: pane.files.len(),
        cursor_index: pane.cursor_index,
        cursor,
        selected_count: pane.selection.len(),
        selected_files,
        selected_folders,
        tab_count: pane.tabs.len(),
        visible_columns: pane.tabs.iter().find(|tab| tab.active).map(|tab| tab.visible_columns),
    }
}

fn capture_operations() -> Vec<RawOperationSnapshot> {
    let Ok(engine) = crate::operations_host::operations() else {
        return Vec::new();
    };
    engine
        .list_operations()
        .into_iter()
        .map(|operation| {
            let progress = engine.get_operation_status(&OperationId::from_wire(operation.operation_id.as_str()));
            capture_operation(operation, progress)
        })
        .collect()
}

fn capture_operation(operation: OperationSnapshot, progress: Option<OperationStatus>) -> RawOperationSnapshot {
    RawOperationSnapshot {
        operation_id: Some(OperationId::from_wire(operation.operation_id)),
        operation_type: operation.operation_type,
        lifecycle: operation.status,
        phase: progress.as_ref().map(|status| status.phase),
        source: operation.source,
        destination: operation.destination,
        current_file: progress.as_ref().and_then(|status| status.current_file.clone()),
        files_done: progress.as_ref().map_or(0, |status| status.files_done),
        files_total: progress.as_ref().map_or(0, |status| status.files_total),
        bytes_done: progress.as_ref().map_or(0, |status| status.bytes_done),
        bytes_total: progress.as_ref().map_or(0, |status| status.bytes_total),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cmdr_fs::testing::test_volume_id;
    use cmdr_fs::volume::friendly_error::ErrorCategory;
    use cmdr_listing::testing::test_listing_id;
    use cmdr_operations::testing::RollbackSupport;
    use cmdr_operations::{LifecycleStatus, WriteOperationPhase, WriteOperationType};

    #[test]
    fn a_captured_listing_failure_keeps_the_variant_and_drops_the_message_and_path_fields() {
        let failure = RecentListingError {
            at_unix_ms: 1_800_000_000_000,
            listing_id: test_listing_id("listing-1"),
            volume_id: test_volume_id("not-a-registered-volume"),
            path: "/Users/private/Projects".to_string(),
            message: "PRIVATE-OS-PROSE".to_string(),
            reason: Some(ListingErrorReason::NotFound {
                path: "/Users/private/PRIVATE-REASON-PATH".to_string(),
            }),
            category: Some(ErrorCategory::NeedsAction),
        };
        let raw = capture_listing_failure(&failure);
        assert_eq!(raw.reason.as_deref(), Some("notFound"));
        assert_eq!(raw.category, Some(ErrorCategory::NeedsAction));
        assert_eq!(raw.backend, None, "an unregistered volume has no backend to report");
        assert!(!format!("{raw:?}").contains("PRIVATE-OS-PROSE"));
        assert!(!format!("{raw:?}").contains("PRIVATE-REASON-PATH"));
    }

    /// The whole-report test's parked work names no path and has no progress, so each field of a
    /// running operation is held here.
    #[test]
    fn a_running_operation_is_captured_field_for_field() {
        let id = "0199a2e7-47d8-7c31-a897-c58f415f4f91";
        let operation = OperationSnapshot {
            operation_id: id.to_string(),
            operation_type: WriteOperationType::Move,
            status: LifecycleStatus::Paused,
            source: Some("/tmp/folder_1".to_string()),
            destination: Some("/tmp/folder_2".to_string()),
            rollback_support: RollbackSupport::Supported,
            reverses: None,
            error: None,
            not_transferred: None,
            can_retry: false,
            items: None,
            conflict_policy: None,
            started_at: None,
        };
        let progress = OperationStatus {
            operation_id: id.to_string(),
            operation_type: WriteOperationType::Move,
            phase: WriteOperationPhase::Copying,
            lifecycle: Some(LifecycleStatus::Paused),
            current_file: Some("file_1.txt".to_string()),
            files_done: 7,
            files_total: 19,
            bytes_done: 11,
            bytes_total: 23,
            started_at: 1_800_000_000_000,
            activity: None,
            size_estimate: None,
        };

        let raw = capture_operation(operation, Some(progress));

        assert_eq!(raw.operation_id.as_ref().map(OperationId::as_str), Some(id));
        assert_eq!(raw.operation_type, WriteOperationType::Move);
        assert_eq!(raw.lifecycle, LifecycleStatus::Paused);
        assert_eq!(raw.phase, Some(WriteOperationPhase::Copying));
        assert_eq!(raw.source.as_deref(), Some("/tmp/folder_1"));
        assert_eq!(raw.destination.as_deref(), Some("/tmp/folder_2"));
        assert_eq!(raw.current_file.as_deref(), Some("file_1.txt"));
        assert_eq!((raw.files_done, raw.files_total), (7, 19));
        assert_eq!((raw.bytes_done, raw.bytes_total), (11, 23));
    }
}
