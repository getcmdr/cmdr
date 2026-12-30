//! "Go to path" end to end on the demo's host: a real `Demo`, its in-memory volume,
//! and the Tauri-shaped JSON in and out, against the desktop's answers.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::commands::Demo;
use crate::events::EventSink;
use crate::tree::DemoTree;

struct Quiet;

impl EventSink for Quiet {
    fn emit(&self, _event: &str, _payload: Value) {}
}

fn demo() -> Demo {
    let tree: DemoTree = serde_json::from_value(json!({
        "volumeId": "root",
        "root": "/",
        "home": "/Users/you",
        "entries": [
            { "path": "/Users", "kind": "dir" },
            { "path": "/Users/you", "kind": "dir" },
            { "path": "/Users/you/Downloads", "kind": "dir" },
            { "path": "/Users/you/notes.md", "kind": "file", "size": 10 },
            { "path": "/Users/you/Shortcut", "kind": "symlink", "symlinkTarget": "/Users/you/Downloads" },
        ],
    }))
    .expect("tree parses");
    Demo::new(tree, Arc::new(Quiet)).expect("valid tree")
}

async fn call(demo: &Demo, command: &str, args: Value) -> Value {
    demo.invoke(command, args)
        .await
        .unwrap_or_else(|e| panic!("{command} refused: {e}"))
}

async fn go(demo: &Demo, input: &str, base_dir: &str) -> Value {
    call(
        demo,
        "resolve_go_to_path",
        json!({ "input": input, "baseDir": base_dir }),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tilde_path_to_a_folder_navigates_into_it() {
    let demo = demo();
    assert_eq!(
        go(&demo, "~/Downloads", "/").await,
        json!({ "kind": "directory", "path": "/Users/you/Downloads", "crossedLink": false })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_names_its_folder_and_itself_relative_to_the_pane() {
    let demo = demo();
    assert_eq!(
        go(&demo, "notes.md", "/Users/you").await,
        json!({ "kind": "file", "path": "/Users/you/notes.md", "parentDir": "/Users/you", "fileName": "notes.md", "crossedLink": false })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn tab_completes_a_typed_path_to_the_folders_there() {
    let demo = demo();
    let tab = async |input: &str, base: &str, ask: &str| {
        let args = json!({ "input": input, "baseDir": base, "ask": ask, "question": "1" });
        call(&demo, "complete_typed_path", args).await
    };
    assert_eq!(
        tab("~/D", "/", "fill").await,
        json!({ "kind": "filled", "text": "~/Downloads/" })
    );
    // A link to a folder is one, and a file isn't.
    assert_eq!(tab("./S", "~", "fill").await["text"], "./Shortcut/");
    assert_eq!(tab("~/n", "/", "fill").await, json!({ "kind": "nothing" }));
    let listed = tab("/Users/you/", "/", "fill").await;
    assert_eq!((&listed["kind"], &listed["total"]), (&json!("several"), &json!(2)));
    assert_eq!(
        listed["folders"][1],
        json!({ "path": "/Users/you/Shortcut", "name": [{ "text": "Shortcut", "matched": false }], "text": "/Users/you/Shortcut/" })
    );
    assert_eq!(tab("~/Sh", "/", "narrow").await["total"], 1);
    assert_eq!(
        call(&demo, "stop_path_completion", json!({ "question": "1" })).await,
        Value::Null
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pane_on_the_tilde_is_a_pane_on_the_home_folder() {
    let demo = demo();
    assert_eq!(go(&demo, "Downloads", "~").await["path"], "/Users/you/Downloads");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_to_a_folder_classifies_as_the_folder_on_the_link_path() {
    let demo = demo();
    assert_eq!(
        go(&demo, "~/Shortcut", "/").await,
        json!({ "kind": "directory", "path": "/Users/you/Shortcut", "crossedLink": false })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_path_lands_on_its_nearest_existing_ancestor() {
    let demo = demo();
    assert_eq!(
        go(&demo, "~/Downloads/nope/deeper", "/").await,
        json!({ "kind": "nearestAncestor", "requested": "/Users/you/Downloads/nope/deeper", "ancestorDir": "/Users/you/Downloads" })
    );
    assert_eq!(
        go(&demo, "/nowhere", "/Users/you").await,
        json!({ "kind": "nearestAncestor", "requested": "/nowhere", "ancestorDir": "/" })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn blank_input_is_invalid() {
    let demo = demo();
    assert_eq!(go(&demo, "   ", "/").await["kind"], "invalid");
}

#[tokio::test(flavor = "multi_thread")]
async fn recent_paths_keep_one_row_per_path_newest_first_and_forget_on_request() {
    let demo = demo();
    for (id, path) in [("a", "/Users/you"), ("b", "/Users/you/Downloads"), ("c", "/Users/you")] {
        call(
            &demo,
            "add_recent_path",
            json!({ "entry": { "id": id, "timestamp": 1_700_000_000_000i64, "path": path } }),
        )
        .await;
    }
    let paths = |rows: &Value| -> Vec<String> {
        rows.as_array()
            .expect("a list")
            .iter()
            .map(|row| row["path"].as_str().expect("a path").to_string())
            .collect()
    };
    let rows = call(&demo, "get_recent_paths", json!({})).await;
    assert_eq!(paths(&rows), ["/Users/you", "/Users/you/Downloads"]);
    let first = rows[0]["id"].as_str().expect("an id").to_string();
    call(&demo, "remove_recent_path", json!({ "id": first })).await;
    assert_eq!(
        paths(&call(&demo, "get_recent_paths", json!({})).await),
        ["/Users/you/Downloads"]
    );
    call(&demo, "clear_recent_paths", json!({})).await;
    assert_eq!(call(&demo, "get_recent_paths", json!({})).await, json!([]));
}

#[test]
fn a_recent_path_entry_crosses_with_the_apps_keys() {
    let keys = crate::events_test::ts_keys("RecentPathEntry");
    assert_eq!(
        keys,
        ["id", "isFile", "path", "timestamp"]
            .into_iter()
            .map(String::from)
            .collect()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_name_offers_the_recent_with_its_number_and_what_the_folder_holds() {
    let demo = demo();
    let entry = json!({ "id": "a", "timestamp": 1, "path": "/Users" });
    call(&demo, "add_recent_path", json!({ "entry": entry })).await;
    let find = async |input: &str| {
        let named_here = go(&demo, input, "/Users/you").await;
        let args = json!({ "input": input, "baseDir": "/Users/you", "namedHere": named_here, "wait": false });
        call(&demo, "find_folders_by_name", args).await
    };

    assert_eq!(
        find("1").await,
        json!({
            "rows": [{
                "path": "/Users", "kind": "folder", "digit": 1, "visited": false, "here": false,
                "name": [{ "text": "Users", "matched": false }],
                "parent": [{ "text": "/", "matched": false }],
            }],
            "more": false,
            "visitsPending": false,
        })
    );
    let rows = find("downloads").await["rows"].clone();
    assert_eq!(rows, json!([]), "the demo's names keep their case");
    let rows = find("Downloads").await["rows"].clone();
    assert_eq!(rows[0]["path"], "/Users/you/Downloads");
    assert_eq!(rows[0]["parent"], json!([{ "text": "~", "matched": false }]));
}

/// The page's pane finds its folders by part of their name, as the app's does.
#[tokio::test(flavor = "multi_thread")]
async fn a_name_offers_the_folders_on_screen() {
    let demo = demo();
    let started = json!({
        "volumeId": "root", "path": "/Users/you", "includeHidden": false,
        "sortBy": "name", "sortOrder": "ascending", "listingId": "pane-1",
    });
    call(&demo, "list_directory_start_streaming", started).await;
    let args = json!({
        "input": "load", "baseDir": "/Users/you", "namedHere": null, "wait": false,
        "pane": { "listingId": "pane-1", "volumeId": "root", "includeHidden": false },
    });
    // The listing lands on a task of its own.
    let found = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            let rows = call(&demo, "find_folders_by_name", args.clone()).await["rows"].clone();
            if rows != json!([]) {
                return rows;
            }
            tokio::task::yield_now().await;
        }
    });
    let rows = found.await.expect("the listing lands");
    assert_eq!(rows[0]["path"], "/Users/you/Downloads");
}
