//! One whole report from a running app: panes, a volume with a session, listing failures, and
//! queued work, read back from the bundle's `manifest.json` and compared field for field.

use cmdr_fs::testing::test_volume_id;
use std::sync::Arc;

use cmdr_listing::testing::test_listing_id;
use cmdr_operations::testing::QueuedOperationFixture;
use serde_json::{Value, json};
use tauri::Manager;

use super::read_zip_entries;
use crate::error_reporter::bundle_builder::BundleRequest;
use crate::error_reporter::{BundleKind, BundleScope, build_bundle};
use crate::file_system::volume::friendly_error::{ErrorCategory, ListingError, ListingErrorReason};
use crate::file_system::volume::{BackendKind, ConnectionState, InMemoryVolume};
use crate::redact::RedactionContext;
use crate::test_support::isolate_secrets;
use cmdr_ui_state::PaneStateStore;
use cmdr_ui_state::pane_state::{PaneFileEntry, PaneSelection, PaneState, TabInfo};

const REPORT_ID: &str = "ERR-AB23X";
const VOLUME_ID: &str = "full-report-test-share";
const FOLDER: &str = "/Volumes/full-report-test-share/folder_1";

fn entry(name: &str, is_directory: bool) -> PaneFileEntry {
    PaneFileEntry {
        name: name.to_string(),
        path: format!("{FOLDER}/{name}"),
        is_directory,
        ..Default::default()
    }
}

/// Twelve rows, of which the frontend loaded the second to the fourth: the cursor sits on the
/// file, and one selected row isn't loaded.
fn share_pane() -> PaneState {
    PaneState {
        path: FOLDER.to_string(),
        volume_id: Some(test_volume_id(VOLUME_ID)),
        volume_name: Some("test_share_1".to_string()),
        files: vec![
            entry("folder_2", true),
            entry("file_1.txt", false),
            entry("folder_3", true),
        ],
        cursor_index: 2,
        loaded_start: 1,
        loaded_end: 4,
        view_mode: "full".to_string(),
        selection: PaneSelection::rows(vec![1, 2, 3, 9]),
        sort_field: "size".to_string(),
        sort_order: "desc".to_string(),
        total_files: 12,
        show_hidden: true,
        tabs: vec![TabInfo {
            id: "tab-1".to_string(),
            path: FOLDER.to_string(),
            pinned: false,
            active: true,
            manual_column_widths: false,
            visible_columns: cmdr_menu::columns::FullColumnSet::DEFAULT,
            column_order: Vec::new(),
            history: None,
        }],
        ..Default::default()
    }
}

fn local_pane() -> PaneState {
    PaneState {
        path: "/tmp/folder_4".to_string(),
        view_mode: "brief".to_string(),
        sort_field: "name".to_string(),
        sort_order: "asc".to_string(),
        show_hidden: true,
        ..Default::default()
    }
}

/// Six failures, one more than a report carries.
fn record_listing_failures() {
    for n in 0..6 {
        let path = format!("{FOLDER}/unreadable_{n}");
        let classified = ListingError {
            category: ErrorCategory::NeedsAction,
            reason: ListingErrorReason::PermissionDenied { path: path.clone() },
            provider: None,
            action_kind: None,
            retry_hint: false,
            raw_detail: String::new(),
        };
        cmdr_ui_state::listing_errors::record(
            &test_listing_id("listing-1"),
            &test_volume_id(VOLUME_ID),
            &path,
            "raw text",
            Some(&classified),
        );
    }
}

fn take(value: &mut Value, key: &str) -> Value {
    value.as_object_mut().expect("an object").remove(key).expect(key)
}

fn keys(value: &Value) -> Vec<&str> {
    let mut keys: Vec<_> = value
        .as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    keys
}

/// A moment only has to be one: the report stamps it as it runs.
fn assert_is_a_moment(value: &Value) {
    let text = value.as_str().expect("a time");
    assert!(cmdr_fs::timestamps::parse_rfc3339(text).is_some(), "{text}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_report_carries_every_field_of_the_running_app() {
    let data = isolate_secrets();
    let index_dir = data.join("cache").join("drive-index");
    std::fs::create_dir_all(&index_dir).expect("the drive-index folder");
    std::fs::write(index_dir.join("index-root.db"), [0_u8; 1000]).expect("an index");
    std::fs::write(index_dir.join("index-root.db-wal"), [0_u8; 24]).expect("its wal");

    let app = tauri::test::mock_app();
    let panes = PaneStateStore::new();
    panes.set_left(local_pane());
    panes.set_right(share_pane());
    panes.set_focused_pane("right".to_string());
    let generation = panes.get_generation();
    app.manage(panes);
    let share = InMemoryVolume::new("test_share_1")
        .with_backend_kind(BackendKind::Smb)
        .with_connection_state(ConnectionState::NeedsSignIn);
    crate::volume_registry::get_volume_manager().register_if_absent(&test_volume_id(VOLUME_ID), Arc::new(share));
    record_listing_failures();
    let _work = QueuedOperationFixture::park_on(crate::operations_host::app_engine(), "full-report");

    crate::error_reporter::set_state_provider(crate::report_state::for_app(app.handle()));

    let request = BundleRequest {
        kind: BundleKind::User,
        scope: BundleScope::flow_a_default(),
        id: Some(REPORT_ID.to_string()),
        user_note: Some("It stopped".to_string()),
        email: None,
    };
    let bundle = build_bundle(app.handle(), request).await.expect("a report");
    let entries = read_zip_entries(&bundle.zip_bytes);
    let mut manifest: Value = serde_json::from_str(&entries["manifest.json"]).expect("JSON");

    let history = take(&mut manifest, "stateHistory");
    assert_state(&history, generation).await;

    let system = take(&mut manifest, "system");
    assert_eq!(system["indexTotalBytes"], 1024);
    assert_eq!(system["indexDbSizes"], json!([1024]));
    assert_eq!(
        keys(&system),
        [
            "cpuLogical",
            "cpuPhysical",
            "dataVolumeFreeBytes",
            "dataVolumeTotalBytes",
            "indexDbSizes",
            "indexTotalBytes",
            "live",
            "macModel",
            "osBuild",
            "preferredLanguage",
            "totalMemoryBytes",
        ]
    );
    assert_eq!(manifest["id"], REPORT_ID);
    assert_eq!(manifest["userNote"], "It stopped");
    assert_eq!(
        keys(&manifest),
        [
            "activeSettings",
            "appVersion",
            "arch",
            "breadcrumbs",
            "buildMode",
            "diagId",
            "generatedAt",
            "id",
            "kind",
            "logLevels",
            "logWatch",
            "os",
            "osVersion",
            "triageSettings",
            "userNote",
        ]
    );
}

async fn assert_state(history: &Value, generation: u64) {
    let redaction = RedactionContext::for_report(REPORT_ID);
    let mut history = history.clone();
    assert_eq!(
        history.as_array().expect("a list").len(),
        1,
        "the capture this report took"
    );
    let state = &mut history[0];

    assert_is_a_moment(&take(state, "capturedAt"));
    for failure in state["recentListingFailures"].as_array_mut().expect("a list") {
        assert_is_a_moment(&take(failure, "at"));
    }
    // This machine's own volumes, so from the same listing rather than written out.
    let volumes: Vec<Value> = cmdr_tools::resources::volumes::snapshot_volumes()
        .await
        .iter()
        .map(|volume| {
            json!({
                "volumeId": redaction.redact_volume_id(&volume.id),
                "name": redaction.redact_volume_name(&volume.name),
                "kind": volume.kind.token(),
                "connection": volume.connection_state,
                "readiness": volume.device_readiness,
            })
        })
        .collect();
    assert!(!volumes.is_empty(), "the Servers row is always there");
    assert_eq!(take(state, "volumes"), json!(volumes));

    let failures: Vec<Value> = (1..6)
        .map(|n| {
            json!({
                "volumeId": redaction.redact_volume_id(VOLUME_ID),
                "backend": "smb",
                "reason": "permissionDenied",
                "category": "needs_action",
                "path": redaction.redact_path(&format!("{FOLDER}/unreadable_{n}")),
            })
        })
        .collect();
    let operation = |lifecycle: &str, phase: Option<&str>| {
        json!({
            "operationId": null,
            "operationType": "copy",
            "lifecycle": lifecycle,
            "phase": phase,
            "source": null,
            "destination": null,
            "currentFile": null,
            "filesDone": 0,
            "filesTotal": 0,
            "bytesDone": 0,
            "bytesTotal": 0,
        })
    };
    assert_eq!(
        *state,
        json!({
            "generation": generation,
            "focused": "right",
            // The left pane's switch, which the frontend keeps the same in both.
            "showHidden": true,
            "panes": [
                {
                    "side": "left",
                    "path": redaction.redact_path("/tmp/folder_4"),
                    "volumeId": null,
                    "volumeName": null,
                    "backend": null,
                    "connection": null,
                    "view": "brief",
                    "sortField": "name",
                    "sortOrder": "ascending",
                    "totalFiles": 0,
                    "loadedCount": 0,
                    "cursorIndex": 0,
                    "cursor": null,
                    "selectedCount": 0,
                    "selectedFiles": 0,
                    "selectedFolders": 0,
                    "tabCount": 0,
                    "visibleColumns": null,
                },
                {
                    "side": "right",
                    "path": redaction.redact_path(FOLDER),
                    "volumeId": redaction.redact_volume_id(VOLUME_ID),
                    "volumeName": redaction.redact_volume_name("test_share_1"),
                    "backend": "smb",
                    "connection": "needs_sign_in",
                    "view": "full",
                    "sortField": "size",
                    "sortOrder": "descending",
                    "totalFiles": 12,
                    "loadedCount": 3,
                    "cursorIndex": 2,
                    "cursor": {
                        "name": redaction.redact_name("file_1.txt", false),
                        "path": redaction.redact_path(&format!("{FOLDER}/file_1.txt")),
                        "role": "file",
                    },
                    "selectedCount": 4,
                    "selectedFiles": 1,
                    "selectedFolders": 2,
                    "tabCount": 1,
                    "visibleColumns": ["size", "date"],
                },
            ],
            "operations": [operation("running", Some("scanning")), operation("queued", None)],
            "recentListingErrorCount": 6,
            "recentListingFailures": failures,
        })
    );
}

/// A report built before the app connects its state still goes out whole, that part aside.
#[tokio::test]
async fn a_report_before_the_state_is_connected_goes_out_without_it() {
    let _data = isolate_secrets();
    let app = tauri::test::mock_app();
    app.manage(PaneStateStore::new());
    crate::error_reporter::state_history::capture_if_due();

    let request = BundleRequest {
        kind: BundleKind::User,
        scope: BundleScope::flow_a_default(),
        id: Some(REPORT_ID.to_string()),
        user_note: Some("It stopped early".to_string()),
        email: None,
    };
    let bundle = build_bundle(app.handle(), request).await.expect("a report");
    let entries = read_zip_entries(&bundle.zip_bytes);
    let manifest: Value = serde_json::from_str(&entries["manifest.json"]).expect("JSON");

    assert_eq!(manifest["stateHistory"], json!([]));
    assert_eq!(manifest["id"], REPORT_ID);
    assert_eq!(manifest["userNote"], "It stopped early");
}
