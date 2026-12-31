//! A row number is only good for the rows it was read from (#2284), and a name only for the one
//! file that has it.

use cmdr_fs::testing::test_volume_id;
use std::sync::{Arc, Mutex};

use tauri::test::{MockRuntime, mock_app};

use super::*;
use crate::ToolCtx;
use cmdr_ui_state::pane_state::PaneSelection;

type Heard = Arc<Mutex<Vec<(String, Value)>>>;

/// An app whose window answers every row event with `reply`, the left pane focused.
fn app_answering(reply: Value) -> (tauri::App<MockRuntime>, Heard) {
    let app = mock_app();
    app.manage(PaneStateStore::new());
    let heard = Heard::default();
    for event in [
        "mcp-select",
        "mcp-select-names",
        "mcp-move-cursor",
        "mcp-scroll-to",
        "mcp-find-results",
    ] {
        let (handle, heard, reply) = (app.handle().clone(), heard.clone(), reply.clone());
        app.listen(event, move |raw| {
            let payload: Value = serde_json::from_str(raw.payload()).expect("a JSON payload");
            let mut reply = reply.clone();
            reply["requestId"] = payload["requestId"].clone();
            heard
                .lock()
                .expect("no poison in a test")
                .push((event.to_string(), payload));
            handle.emit("mcp-response", reply).expect("an answer");
        });
    }
    (app, heard)
}

fn focused(app: &tauri::App<MockRuntime>) -> String {
    app.state::<PaneStateStore>().get_focused_pane()
}

async fn select(app: &tauri::App<MockRuntime>, params: Value) -> ToolResult {
    file_ops::execute_select_command(app.handle(), &params).await
}

/// A caller without a grant.
fn anyone() -> ToolCtx {
    ToolCtx::for_test(
        crate::Caller::External { direct: true },
        tokio_util::sync::CancellationToken::new(),
    )
}

async fn move_cursor(app: &tauri::App<MockRuntime>, params: Value) -> ToolResult {
    nav::execute_nav_command_with_params(app.handle(), &anyone(), "move_cursor", &params).await
}

async fn scroll_to(app: &tauri::App<MockRuntime>, params: Value) -> ToolResult {
    nav::execute_nav_command_with_params(app.handle(), &anyone(), "scroll_to", &params).await
}

#[tokio::test]
async fn a_row_number_with_no_revision_is_refused_before_anything_happens() {
    let (app, heard) = app_answering(json!({ "ok": true }));
    let refusals = [
        select(&app, json!({ "pane": "right", "start": 12, "count": 1 })).await,
        select(
            &app,
            json!({ "pane": "right", "start": 12, "count": 1, "rowRevision": "7" }),
        )
        .await,
        move_cursor(&app, json!({ "pane": "right", "index": 12 })).await,
        scroll_to(&app, json!({ "pane": "right", "index": 12 })).await,
    ];
    for refusal in refusals {
        let refusal = refusal.expect_err("no revision, no row");
        assert_eq!(
            refusal.data,
            Some(json!({ "refusal": "invalidParams", "missingProperties": ["rowRevision"] }))
        );
        assert!(refusal.message.contains("cmdr://state"), "{}", refusal.message);
    }
    assert!(heard.lock().expect("no poison in a test").is_empty());
    assert_eq!(focused(&app), "left", "a refused call moves no focus");
}

#[tokio::test]
async fn an_old_revision_keeps_its_own_token_and_moves_no_focus() {
    let (app, heard) = app_answering(json!({ "ok": false, "refusal": "rowsChanged", "error": "The rows changed." }));
    let refusals = [
        select(
            &app,
            json!({ "pane": "right", "start": 12, "count": 1, "rowRevision": 7 }),
        )
        .await,
        move_cursor(&app, json!({ "pane": "right", "index": 12, "rowRevision": 7 })).await,
        // It moves the cursor too, and a rename without a name acts on the cursor's file.
        scroll_to(&app, json!({ "pane": "right", "index": 12, "rowRevision": 7 })).await,
    ];
    for refusal in refusals {
        let refusal = refusal.expect_err("an old revision");
        assert_eq!(refusal.data, Some(json!({ "refusal": "rowsChanged" })));
    }
    let heard = heard.lock().expect("no poison in a test");
    assert_eq!(heard.len(), 3);
    for (event, payload) in heard.iter() {
        assert_eq!(payload["rowRevision"], json!(7), "{event}");
    }
    assert_eq!(focused(&app), "left");
}

#[tokio::test]
async fn a_current_revision_goes_through_and_focuses_the_pane() {
    let (app, _) = app_answering(json!({ "ok": true }));
    select(
        &app,
        json!({ "pane": "right", "start": 12, "count": 1, "rowRevision": 7 }),
    )
    .await
    .expect("the window said yes");
    assert_eq!(focused(&app), "right");
    move_cursor(&app, json!({ "pane": "left", "index": 12, "rowRevision": 7 }))
        .await
        .expect("the window said yes");
    assert_eq!(focused(&app), "left");
    scroll_to(&app, json!({ "pane": "right", "index": 12, "rowRevision": 7 }))
        .await
        .expect("the window said yes");
    assert_eq!(focused(&app), "right");
}

#[tokio::test]
async fn names_all_and_clearing_need_no_revision() {
    let (app, _) = app_answering(json!({ "ok": true }));
    for params in [
        json!({ "pane": "left", "names": ["a.txt"] }),
        json!({ "pane": "left", "all": true }),
        json!({ "pane": "left", "count": 0 }),
    ] {
        select(&app, params.clone())
            .await
            .unwrap_or_else(|error| panic!("{params}: {error:?}"));
    }
    move_cursor(&app, json!({ "pane": "left", "filename": "a.txt" }))
        .await
        .expect("a name needs none");
}

/// A pane of 250 results, of which the mirror holds the first 100: one `notes.txt` among them.
fn long_results() -> PaneState {
    PaneState {
        path: "search-results://sr-1".to_string(),
        volume_id: Some(test_volume_id("search-results")),
        files: (0..100)
            .map(|row| PaneFileEntry {
                name: if row == 3 {
                    "notes.txt".to_string()
                } else {
                    format!("{row}.txt")
                },
                path: if row == 3 {
                    "/a/notes.txt".to_string()
                } else {
                    format!("/a/{row}.txt")
                },
                ..Default::default()
            })
            .collect(),
        total_files: 250,
        loaded_end: 100,
        selection: PaneSelection::rows(vec![]),
        ..Default::default()
    }
}

/// The second `notes.txt` sits past the loaded rows, where `tag_in_pane` and `multi_rename` never looked:
/// they acted on the first.
#[tokio::test]
async fn a_name_two_results_share_is_refused_wherever_the_second_one_sits() {
    let (app, heard) = app_answering(json!({ "ok": true, "found": [
        { "total": 2, "paths": ["/a/notes.txt", "/z/notes.txt"] },
    ] }));
    let names = ["notes.txt".to_string()];
    let refusal = pane_target_paths(app.handle(), "left", &long_results(), Some(&names))
        .await
        .expect_err("two files");
    assert_eq!(
        refusal.data,
        Some(json!({ "refusal": "ambiguousName", "paths": ["/a/notes.txt", "/z/notes.txt"] }))
    );
    let heard = heard.lock().expect("no poison in a test");
    assert_eq!(heard[0].0, "mcp-find-results");
    assert_eq!(heard[0].1["names"], json!(["notes.txt"]));
}

/// Thousands of results can share a name (`index.js`), so the window cuts the paths, and the
/// refusal says how many there are.
#[tokio::test]
async fn a_cut_list_of_same_named_results_says_the_real_count() {
    let (app, _) = app_answering(json!({ "ok": true, "found": [
        { "total": 4000, "paths": ["/a/index.js", "/b/index.js"] },
    ] }));
    let names = ["index.js".to_string()];
    let refusal = pane_target_paths(app.handle(), "left", &long_results(), Some(&names))
        .await
        .expect_err("many files");
    let data = refusal.data.expect("facts");
    assert_eq!(data["total"], json!(4000));
    assert_eq!(data["paths"], json!(["/a/index.js", "/b/index.js"]));
}

#[tokio::test]
async fn a_result_past_the_loaded_rows_is_found_by_name_and_a_missing_one_is_named() {
    let (app, _) = app_answering(json!({ "ok": true, "found": [
        { "total": 1, "paths": ["/z/far.txt"] },
    ] }));
    let far = ["far.txt".to_string()];
    assert_eq!(
        pane_target_paths(app.handle(), "left", &long_results(), Some(&far))
            .await
            .expect("one file"),
        vec!["/z/far.txt"]
    );

    let (app, _) = app_answering(json!({ "ok": true, "found": [{ "total": 0, "paths": [] }] }));
    let refusal = pane_target_paths(app.handle(), "left", &long_results(), Some(&far))
        .await
        .expect_err("no such result");
    assert!(refusal.message.contains("far.txt"), "{}", refusal.message);
}

/// A folder's names are its own, so nobody asks the window about them; and a reply that names no
/// file per name asked is no answer.
#[tokio::test]
async fn a_folder_asks_nobody_and_a_short_answer_is_no_answer() {
    let (app, heard) = app_answering(json!({ "ok": true, "found": [] }));
    let folder = PaneState {
        path: "/a".to_string(),
        ..long_results()
    };
    let names = ["notes.txt".to_string()];
    assert_eq!(
        pane_target_paths(app.handle(), "left", &folder, Some(&names))
            .await
            .expect("one row"),
        vec!["/a/notes.txt"]
    );
    assert!(heard.lock().expect("no poison in a test").is_empty());
    assert!(
        pane_target_paths(app.handle(), "left", &long_results(), Some(&names))
            .await
            .is_err()
    );
}
