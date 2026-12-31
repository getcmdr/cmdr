//! With nothing selected, no tool that acts on a pane's selection takes the file under the cursor
//! (#2369): the cursor stands wherever the pane left it, on a file nobody asked about.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use cmdr_ui_state::pane_state::{PaneFileEntry, PaneSelection};
use tauri::test::{MockRuntime, mock_app};

use super::*;
use crate::ToolCtx;

/// An app whose left pane stands on `a.txt`, and how many dialogs its window was asked for.
fn app_with_left_pane(selection: PaneSelection) -> (tauri::App<MockRuntime>, Arc<AtomicUsize>) {
    let app = mock_app();
    let store = PaneStateStore::new();
    store.set_left(PaneState {
        path: "/test".to_string(),
        files: vec![PaneFileEntry {
            name: "a.txt".to_string(),
            path: "/test/a.txt".to_string(),
            ..Default::default()
        }],
        total_files: 1,
        selection,
        ..Default::default()
    });
    app.manage(store);
    let asked = Arc::new(AtomicUsize::new(0));
    for event in ["mcp-sync-state", "mcp-delete", "mcp-compress", "mcp-change-attributes"] {
        let (handle, asked) = (app.handle().clone(), Arc::clone(&asked));
        app.listen(event, move |raw| {
            let payload: Value = serde_json::from_str(raw.payload()).expect("a JSON payload");
            let is_push = event == "mcp-sync-state";
            if !is_push {
                asked.fetch_add(1, Ordering::SeqCst);
            }
            // The window has no dialog to give, which ends a call that got this far at once.
            let answer = json!({ "requestId": payload["requestId"], "ok": is_push, "error": "no dialog here" });
            handle.emit("mcp-response", answer).expect("an answer");
        });
    }
    (app, asked)
}

async fn call(app: &tauri::App<MockRuntime>, tool: &str) -> ToolError {
    let ctx = ToolCtx::for_test(
        crate::Caller::External { direct: true },
        tokio_util::sync::CancellationToken::new(),
    );
    let (app, params) = (app.handle(), json!({ "pane": "left" }));
    match tool {
        "initiate_delete" => file_ops::execute_delete(app, &ctx, &params).await,
        "initiate_compress" => file_ops::execute_compress(app, &ctx, &params).await,
        "initiate_change_attributes" => attributes::execute_change_attributes(app, &ctx, &params).await,
        "multi_rename" => multi_rename::execute_multi_rename(app, &ctx, &params).await,
        other => panic!("no such tool here: {other}"),
    }
    .expect_err(tool)
}

#[tokio::test]
async fn a_tool_with_nothing_selected_refuses_the_file_under_the_cursor() {
    for (tool, by_name) in [
        ("initiate_delete", "trash"),
        ("initiate_compress", "compress"),
        ("initiate_change_attributes", "select"),
        ("multi_rename", "'names'"),
    ] {
        let (app, asked) = app_with_left_pane(PaneSelection::default());
        let err = call(&app, tool).await;
        assert_eq!(
            err.data,
            Some(json!({ "refusal": "noSelection" })),
            "{tool}: {}",
            err.message
        );
        assert!(err.message.contains("left pane"), "{tool}: {}", err.message);
        assert!(err.message.contains(by_name), "{tool}: {}", err.message);
        assert_eq!(asked.load(Ordering::SeqCst), 0, "{tool} asked for no dialog");
    }
}

#[tokio::test]
async fn a_selection_still_opens_the_dialog() {
    for tool in ["initiate_delete", "initiate_compress", "initiate_change_attributes"] {
        let (app, asked) = app_with_left_pane(PaneSelection::rows([0]));
        let err = call(&app, tool).await;
        assert_ne!(err.data, Some(json!({ "refusal": "noSelection" })), "{tool}");
        assert_eq!(asked.load(Ordering::SeqCst), 1, "{tool} asked for its dialog");
    }
}
