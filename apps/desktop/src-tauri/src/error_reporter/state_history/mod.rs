//! Bounded, process-local state history for error-report bundles.
//!
//! The app hands its state over through the provider in `provider.rs`. Raw names and paths live
//! in those input structs and are transformed with the bundle's [`RedactionContext`] when the
//! manifest is assembled. Nothing here writes to logs or disk.

use crate::ignore_poison::IgnorePoison;
use crate::redact::RedactionContext;
use std::collections::VecDeque;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

mod provider;
mod report_types;
pub(crate) use provider::*;
pub use report_types::*;

const CAPACITY: usize = 8;
const THROTTLE: Duration = Duration::from_secs(30);

static HISTORY: LazyLock<Mutex<StateHistory>> = LazyLock::new(|| Mutex::new(StateHistory::default()));

/// One capture, in the place its reservation gave it.
struct Capture {
    sequence: u64,
    state: ReportState,
}

#[derive(Default)]
struct StateHistory {
    last_capture_at: Option<Instant>,
    next_sequence: u64,
    snapshots: VecDeque<Capture>,
    /// Report ids that already took their capture, newest last, bounded like the ring.
    captured_reports: VecDeque<String>,
}

impl StateHistory {
    fn reserve(&mut self, now: Instant) -> Option<u64> {
        if self
            .last_capture_at
            .and_then(|last| now.checked_duration_since(last))
            .is_some_and(|elapsed| elapsed < THROTTLE)
        {
            return None;
        }
        self.last_capture_at = Some(now);
        let sequence = self.next_sequence;
        self.next_sequence = self.next_sequence.saturating_add(1);
        Some(sequence)
    }

    /// A sequence for a report's own capture, once per report id: preview and send rebuild one
    /// report, and the send must ship the capture the preview showed, in one ring slot. No
    /// throttle, and the error throttle's clock is left alone.
    fn reserve_for_report(&mut self, report_id: &str) -> Option<u64> {
        if self.captured_reports.iter().any(|id| id == report_id) {
            return None;
        }
        self.captured_reports.push_back(report_id.to_string());
        while self.captured_reports.len() > CAPACITY {
            self.captured_reports.pop_front();
        }
        let sequence = self.next_sequence;
        self.next_sequence = self.next_sequence.saturating_add(1);
        Some(sequence)
    }

    fn store(&mut self, sequence: u64, state: ReportState) {
        let insertion = self
            .snapshots
            .iter()
            .position(|existing| existing.sequence > sequence)
            .unwrap_or(self.snapshots.len());
        self.snapshots.insert(insertion, Capture { sequence, state });
        while self.snapshots.len() > CAPACITY {
            self.snapshots.pop_front();
        }
    }

    #[cfg(test)]
    fn record(&mut self, now: Instant, state: ReportState) -> bool {
        let Some(sequence) = self.reserve(now) else {
            return false;
        };
        self.store(sequence, state);
        true
    }

    fn snapshot(&self) -> Vec<ReportState> {
        self.snapshots.iter().map(|capture| capture.state.clone()).collect()
    }
}

/// Reserve this error's throttled slot and capture typed state away from the logging caller. Does
/// nothing before the app connects its provider, the throttle's clock included.
pub(super) fn capture_if_due() {
    let Some(state_now) = provider() else {
        return;
    };
    let Some(sequence) = HISTORY.lock_ignore_poison().reserve(Instant::now()) else {
        return;
    };
    tauri::async_runtime::spawn(async move {
        if let Some(state) = state_now().await {
            HISTORY.lock_ignore_poison().store(sequence, state);
        }
    });
}

/// Capture the state now, for the report being built. The ring otherwise only fills on
/// `log_error!`, and plenty of reported failures log below error level, which left their
/// reports without any state at all. ❗ A report never waits on the provider being there: before
/// the app connects one, it ships without state.
pub(super) async fn capture_for_report(report_id: &str) {
    let Some(sequence) = HISTORY.lock_ignore_poison().reserve_for_report(report_id) else {
        return;
    };
    let Some(state_now) = provider() else {
        return;
    };
    if let Some(state) = state_now().await {
        HISTORY.lock_ignore_poison().store(sequence, state);
    }
}

/// Transform the current process's history with one report's correlation context.
pub(super) fn for_report(redaction: &RedactionContext) -> Vec<DiagnosticStateSnapshot> {
    let snapshots = HISTORY.lock_ignore_poison().snapshot();
    redact_snapshots(&snapshots, redaction)
}

/// An operation id ships only when it's a genuine random one: anything else could spell a name.
fn keep_operation_id(id: &str) -> Option<String> {
    uuid::Uuid::parse_str(id)
        .ok()
        .filter(|id| id.get_version() == Some(uuid::Version::SortRand))
        .map(|_| id.to_string())
}

fn redact_snapshots(snapshots: &[ReportState], redaction: &RedactionContext) -> Vec<DiagnosticStateSnapshot> {
    snapshots
        .iter()
        .map(|snapshot| DiagnosticStateSnapshot {
            captured_at: cmdr_fs::timestamps::rfc3339(snapshot.captured_at),
            generation: snapshot.generation,
            focused: snapshot.focused,
            show_hidden: snapshot.show_hidden,
            panes: snapshot
                .panes
                .iter()
                .map(|pane| DiagnosticPaneSnapshot {
                    side: pane.side,
                    path: redaction.redact_path(&pane.path),
                    volume_id: pane.volume_id.as_deref().map(|id| redaction.redact_volume_id(id)),
                    volume_name: pane
                        .volume_name
                        .as_deref()
                        .map(|name| redaction.redact_volume_name(name)),
                    backend: pane.backend,
                    connection: pane.connection,
                    view: pane.view,
                    sort_field: pane.sort_field,
                    sort_order: pane.sort_order,
                    total_files: pane.total_files,
                    loaded_count: pane.loaded_count,
                    cursor_index: pane.cursor_index,
                    cursor: pane.cursor.as_ref().map(|cursor| DiagnosticEntryIdentity {
                        name: redaction.redact_name(&cursor.name, cursor.role == EntryRole::Folder),
                        path: redaction.redact_path(&cursor.path),
                        role: cursor.role,
                    }),
                    selected_count: pane.selected_count,
                    selected_files: pane.selected_files,
                    selected_folders: pane.selected_folders,
                    tab_count: pane.tab_count,
                    visible_columns: pane.visible_columns,
                })
                .collect(),
            operations: snapshot
                .operations
                .iter()
                .map(|operation| DiagnosticOperationSnapshot {
                    operation_id: operation
                        .operation_id
                        .as_ref()
                        .and_then(|id| keep_operation_id(id.as_str())),
                    operation_type: operation.operation_type,
                    lifecycle: operation.lifecycle,
                    phase: operation.phase,
                    source: operation.source.as_deref().map(|path| redaction.redact_path(path)),
                    destination: operation.destination.as_deref().map(|path| redaction.redact_path(path)),
                    current_file: operation
                        .current_file
                        .as_deref()
                        .map(|name| redaction.redact_name(name, false)),
                    files_done: operation.files_done,
                    files_total: operation.files_total,
                    bytes_done: operation.bytes_done,
                    bytes_total: operation.bytes_total,
                })
                .collect(),
            volumes: snapshot
                .volumes
                .iter()
                .map(|volume| DiagnosticVolumeSnapshot {
                    volume_id: redaction.redact_volume_id(&volume.id),
                    name: redaction.redact_volume_name(&volume.name),
                    kind: volume.kind,
                    connection: volume.connection,
                    readiness: volume.readiness,
                })
                .collect(),
            recent_listing_error_count: snapshot.recent_listing_error_count,
            recent_listing_failures: snapshot
                .recent_listing_failures
                .iter()
                .map(|failure| DiagnosticListingFailure {
                    at: failure.at.map(cmdr_fs::timestamps::rfc3339),
                    volume_id: redaction.redact_volume_id(&failure.volume_id),
                    backend: failure.backend,
                    reason: failure.reason.clone(),
                    category: failure.category,
                    path: redaction.redact_path(&failure.path),
                })
                .collect(),
        })
        .collect()
}

#[cfg(test)]
pub(super) const PRIVACY_TEST_RAW_NAME: &str = "PRIVATE-NAME-SENTINEL-ASYMMETRIC.pdf";
#[cfg(test)]
pub(super) const PRIVACY_TEST_RAW_PATH: &str = "/mnt/<test_user_4-smith>/client secret";
#[cfg(test)]
pub(super) const PRIVACY_TEST_EXTERNAL_PROSE: &str = "PRIVATE-EXTERNAL-PROSE-SENTINEL-ASYMMETRIC";

/// Build adversarial raw state through the same pane projection and report transform as
/// production. The omitted MCP-only fields deliberately carry prose and names so archive-level
/// tests prove that functional MCP state did not become diagnostic payload by accident.
#[cfg(test)]
pub(super) fn privacy_fixture_for_test(redaction: &RedactionContext) -> Vec<DiagnosticStateSnapshot> {
    use crate::report_state::{capture_listing_failure, capture_pane};
    use cmdr_fs::volume::friendly_error::{ErrorCategory, ListingErrorReason};
    use cmdr_operation_log::types::OperationId;
    use cmdr_operations::{LifecycleStatus, WriteOperationPhase, WriteOperationType};
    use cmdr_ui_state::listing_errors::RecentListingError;
    use cmdr_ui_state::pane_state::{MountErrorInfo, PaneFileEntry, PaneState, TabInfo, TypeToJumpInfo};

    let pane = PaneState {
        path: PRIVACY_TEST_RAW_PATH.to_string(),
        volume_id: Some(cmdr_fs::testing::test_volume_id(
            "smb-private-host-private-share-0123456789abcdef",
        )),
        volume_name: Some("PRIVATE-VOLUME-NAME-SENTINEL".to_string()),
        files: vec![
            PaneFileEntry {
                name: PRIVACY_TEST_RAW_NAME.to_string(),
                path: PRIVACY_TEST_RAW_PATH.to_string(),
                ..Default::default()
            },
            PaneFileEntry {
                name: PRIVACY_TEST_EXTERNAL_PROSE.to_string(),
                path: format!("/Users/private-account/{PRIVACY_TEST_EXTERNAL_PROSE}"),
                is_directory: true,
                ..Default::default()
            },
        ],
        cursor_index: 0,
        view_mode: "full".to_string(),
        selection: cmdr_ui_state::pane_state::PaneSelection::rows(vec![0, 1]),
        sort_field: "size".to_string(),
        sort_order: "desc".to_string(),
        total_files: 91,
        loaded_end: 2,
        show_hidden: true,
        tabs: vec![TabInfo {
            id: PRIVACY_TEST_EXTERNAL_PROSE.to_string(),
            path: format!("/Users/private-account/{PRIVACY_TEST_EXTERNAL_PROSE}"),
            pinned: true,
            active: true,
            manual_column_widths: false,
            visible_columns: cmdr_menu::columns::FullColumnSet::DEFAULT,
            column_order: Vec::new(),
            history: None,
        }],
        type_to_jump: Some(TypeToJumpInfo {
            buffer: PRIVACY_TEST_EXTERNAL_PROSE.to_string(),
            indicator_visible: true,
            indicator_stale: false,
            last_matched_name: Some(PRIVACY_TEST_EXTERNAL_PROSE.to_string()),
        }),
        mount_error: Some(MountErrorInfo {
            share: "PRIVATE-REMOTE-SHARE-SENTINEL".to_string(),
            reason: "timeout".to_string(),
            message: PRIVACY_TEST_EXTERNAL_PROSE.to_string(),
        }),
        ..Default::default()
    };
    let mut raw_pane = capture_pane(PaneSide::Right, &pane);
    raw_pane.backend = Some(ReportBackend::Smb);
    raw_pane.connection = Some(ReportConnectionState::NeedsSignIn);

    let raw = ReportState {
        captured_at: cmdr_fs::timestamps::parse_rfc3339("2027-01-15T08:00:00+00:00").expect("test timestamp is valid"),
        generation: 73,
        focused: Some(PaneSide::Right),
        show_hidden: true,
        panes: vec![raw_pane],
        operations: vec![RawOperationSnapshot {
            operation_id: Some(OperationId::from_wire("0199a2e7-47d8-7c31-a897-c58f415f4f91")),
            operation_type: WriteOperationType::Copy,
            lifecycle: LifecycleStatus::Paused,
            phase: Some(WriteOperationPhase::Copying),
            source: Some(PRIVACY_TEST_RAW_PATH.to_string()),
            destination: Some(
                "smb://private-user:private-password@private-host.local/private-share/private-folder".to_string(),
            ),
            current_file: Some(PRIVACY_TEST_RAW_NAME.to_string()),
            files_done: 7,
            files_total: 19,
            bytes_done: 11,
            bytes_total: 23,
        }],
        volumes: vec![RawVolumeSnapshot {
            id: "smb-private-host-private-share-0123456789abcdef".to_string(),
            name: "PRIVATE-VOLUME-NAME-SENTINEL".to_string(),
            kind: Some(ReportVolumeKind::Smb),
            connection: Some(ReportConnectionState::NeedsSignIn),
            readiness: None,
        }],
        recent_listing_error_count: 5,
        recent_listing_failures: vec![capture_listing_failure(&RecentListingError {
            at_unix_ms: 1_800_000_000_000,
            listing_id: cmdr_listing::testing::test_listing_id("listing-1"),
            volume_id: cmdr_fs::testing::test_volume_id("smb-private-host-private-share-0123456789abcdef"),
            path: PRIVACY_TEST_RAW_PATH.to_string(),
            message: PRIVACY_TEST_EXTERNAL_PROSE.to_string(),
            reason: Some(ListingErrorReason::PermissionDenied {
                path: PRIVACY_TEST_RAW_PATH.to_string(),
            }),
            category: Some(ErrorCategory::NeedsAction),
        })],
    };
    redact_snapshots(&[raw], redaction)
}

#[cfg(test)]
mod tests;
