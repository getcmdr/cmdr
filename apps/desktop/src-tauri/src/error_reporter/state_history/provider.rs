//! What the app tells a report about its state, and who answers it. The app connects one provider
//! at launch (`crate::report_state`), so this module names no pane, volume, or operation store.
//! ❗ These types are private input: only `super::redact_snapshots` turns them into what ships.

use std::pin::Pin;
use std::sync::OnceLock;

use cmdr_fs::volume::friendly_error::ErrorCategory;
use cmdr_operations::{LifecycleStatus, WriteOperationPhase, WriteOperationType};
use jiff::Timestamp;

use super::{
    EntryRole, PaneSide, PaneSortField, PaneSortOrder, PaneView, ReportBackend, ReportConnectionState,
    ReportDeviceReadiness, ReportVolumeKind,
};

/// The state now, or `None` while there's none to tell.
pub(crate) type StateNow = Pin<Box<dyn Future<Output = Option<ReportState>> + Send>>;

type Provider = Box<dyn Fn() -> StateNow + Send + Sync>;

static PROVIDER: OnceLock<Provider> = OnceLock::new();

/// Connects who answers for the app's state. Until then, a report goes out without it. A second
/// call keeps the first.
pub(crate) fn set_state_provider(provider: impl Fn() -> StateNow + Send + Sync + 'static) {
    // allowed-discarded-outcome: `setup()` connects it once
    let _ = PROVIDER.set(Box::new(provider));
}

/// The connected provider.
pub(super) fn provider() -> Option<&'static Provider> {
    PROVIDER.get()
}

/// The app's state at one moment, as the app hands it over: raw names and paths included.
#[derive(Debug, Clone)]
pub(crate) struct ReportState {
    pub(crate) captured_at: Timestamp,
    pub(crate) generation: u64,
    pub(crate) focused: Option<PaneSide>,
    pub(crate) show_hidden: bool,
    pub(crate) panes: Vec<RawPaneSnapshot>,
    pub(crate) operations: Vec<RawOperationSnapshot>,
    pub(crate) volumes: Vec<RawVolumeSnapshot>,
    pub(crate) recent_listing_error_count: usize,
    pub(crate) recent_listing_failures: Vec<RawListingFailure>,
}

#[derive(Debug, Clone)]
pub(crate) struct RawVolumeSnapshot {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) kind: Option<ReportVolumeKind>,
    pub(crate) connection: Option<ReportConnectionState>,
    pub(crate) readiness: Option<ReportDeviceReadiness>,
}

#[derive(Debug, Clone)]
pub(crate) struct RawListingFailure {
    pub(crate) at: Option<Timestamp>,
    pub(crate) volume_id: String,
    pub(crate) backend: Option<ReportBackend>,
    pub(crate) reason: Option<String>,
    pub(crate) category: Option<ErrorCategory>,
    pub(crate) path: String,
}

#[derive(Debug, Clone)]
pub(crate) struct RawPaneSnapshot {
    pub(crate) side: PaneSide,
    pub(crate) path: String,
    pub(crate) volume_id: Option<String>,
    pub(crate) volume_name: Option<String>,
    pub(crate) backend: Option<ReportBackend>,
    pub(crate) connection: Option<ReportConnectionState>,
    pub(crate) view: Option<PaneView>,
    pub(crate) sort_field: Option<PaneSortField>,
    pub(crate) sort_order: Option<PaneSortOrder>,
    pub(crate) total_files: usize,
    pub(crate) loaded_count: usize,
    pub(crate) cursor_index: usize,
    pub(crate) cursor: Option<RawEntryIdentity>,
    pub(crate) selected_count: usize,
    pub(crate) selected_files: usize,
    pub(crate) selected_folders: usize,
    pub(crate) tab_count: usize,
    pub(crate) visible_columns: Option<cmdr_menu::columns::FullColumnSet>,
}

#[derive(Debug, Clone)]
pub(crate) struct RawEntryIdentity {
    pub(crate) name: String,
    pub(crate) path: String,
    pub(crate) role: EntryRole,
}

#[derive(Debug, Clone)]
pub(crate) struct RawOperationSnapshot {
    /// As the engine named it. The transform keeps only a genuine random one.
    pub(crate) operation_id: Option<String>,
    pub(crate) operation_type: WriteOperationType,
    pub(crate) lifecycle: LifecycleStatus,
    pub(crate) phase: Option<WriteOperationPhase>,
    pub(crate) source: Option<String>,
    pub(crate) destination: Option<String>,
    pub(crate) current_file: Option<String>,
    pub(crate) files_done: usize,
    pub(crate) files_total: usize,
    pub(crate) bytes_done: u64,
    pub(crate) bytes_total: u64,
}
