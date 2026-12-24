//! The transfer dialog's destination box: a typed `..` resolves before the engine sees it, by the
//! desktop's own rule (`cmdr_fs::typed_destination`), so the dialog's checks and the copy all name
//! one folder. The desktop's twin: `commands/wire_path_destination_test.rs`.

use std::sync::Arc;

use cmdr_fs::volume::{InMemoryVolume, WriteAccess};
use serde_json::{Value, json};

use super::commands_test::{Collector, call, config, copy};
use crate::commands::Demo;
use crate::tree::DemoTree;

/// `a.txt` sits in `/Users/you` and in its `Documents`; `only here.txt` in `Documents` alone.
fn demo() -> (Demo, Arc<Collector>) {
    let tree: DemoTree = serde_json::from_value(json!({
        "volumeId": "root",
        "root": "/",
        "home": "/Users/you",
        "entries": [
            { "path": "/Users", "kind": "dir" },
            { "path": "/Users/you", "kind": "dir" },
            { "path": "/Users/you/a.txt", "kind": "file", "size": 1_000 },
            { "path": "/Users/you/Documents", "kind": "dir" },
            { "path": "/Users/you/Documents/a.txt", "kind": "file", "size": 7 },
            { "path": "/Users/you/Documents/only here.txt", "kind": "file", "size": 7 },
        ],
    }))
    .expect("tree parses");
    let events = Arc::new(Collector::default());
    let demo = Demo::new(tree, Arc::clone(&events) as _).expect("valid tree");
    (demo, events)
}

/// Whether the demo's volume holds something at `path`.
async fn is_there(demo: &Demo, path: &str) -> bool {
    let kinds = call(demo, "stat_paths_kinds", json!({ "paths": [path] })).await;
    !kinds["data"][0].is_null()
}

fn move_args(source: &str, dest: &str) -> Value {
    json!({
        "sourceVolumeId": "root", "sourcePaths": [source], "destVolumeId": "root", "destPath": dest,
        "config": config("stop"), "initiator": "user",
    })
}

/// A copy to a `..` lands in the parent, and a `..` above the root stays at the root.
#[tokio::test(flavor = "multi_thread")]
async fn a_copy_to_a_dot_dot_destination_lands_in_the_parent() {
    for (dest, landed) in [
        ("/Users/you/Documents/..", "/Users/you/only here.txt"),
        ("/Users/you/Documents/../../", "/Users/only here.txt"),
        ("/Users/../../..", "/only here.txt"),
        // Relative text hangs off the root, as it does with no `..` in it.
        ("Users/you/..", "/Users/only here.txt"),
        // The home folder, as the desktop expands it.
        ("~/Documents/..", "/Users/you/only here.txt"),
    ] {
        let (demo, events) = demo();
        let copied = copy(&demo, &["/Users/you/Documents/only here.txt"], dest, "stop").await;
        assert_eq!(events.settled(&copied).await, "write-complete", "{dest}");
        assert!(is_there(&demo, landed).await, "{dest} should land at: {landed}");
        assert!(is_there(&demo, "/Users/you/Documents/only here.txt").await);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_move_to_a_dot_dot_destination_lands_in_the_parent() {
    let (demo, events) = demo();
    let source = "/Users/you/Documents/only here.txt";
    let moved = call(
        &demo,
        "move_between_volumes",
        move_args(source, "/Users/you/Documents/.."),
    )
    .await;
    let moved = moved["operationId"].as_str().expect("an operation id");
    assert_eq!(events.settled(moved).await, "write-complete");
    assert!(is_there(&demo, "/Users/you/only here.txt").await);
    assert!(!is_there(&demo, source).await);
}

/// Text that resolves to no place on the volume refuses as the desktop's start does, naming the
/// text as typed.
#[tokio::test(flavor = "multi_thread")]
async fn a_dot_dot_destination_on_another_volume_is_not_found() {
    let (demo, events) = demo();
    let dest = "sftp://u@h:22/a/..";
    let refused = demo
        .invoke(
            "copy_between_volumes",
            move_args("/Users/you/Documents/only here.txt", dest),
        )
        .await
        .expect_err("no place on the page's volume");
    assert_eq!(refused, json!({ "type": "destination_not_found", "path": dest }));
    let access = call(
        &demo,
        "destination_write_access",
        json!({ "destVolumeId": "root", "destPath": dest }),
    )
    .await;
    assert_eq!(access, json!(WriteAccess::Unknown));
    assert_eq!(events.count("write-complete"), 0);
}

/// The scan finds the clash where the copy will land: `a.txt` in the parent, and no
/// `only here.txt`, which only `Documents` holds.
#[tokio::test(flavor = "multi_thread")]
async fn the_conflict_scan_looks_in_the_parent_a_dot_dot_names() {
    let (demo, _events) = demo();
    let clashes = call(
        &demo,
        "scan_volume_for_conflicts",
        json!({
            "checkId": "check-1", "volumeId": "root", "destPath": "/Users/you/Documents/..",
            "sourceItems": [
                { "name": "a.txt", "size": 7, "modified": null },
                { "name": "only here.txt", "size": 7, "modified": null },
            ],
        }),
    )
    .await;
    let clashes = clashes.as_array().expect("a list");
    assert_eq!(clashes.len(), 1, "{clashes:?}");
    assert_eq!(clashes[0]["destPath"], "/Users/you/a.txt");
    assert_eq!(clashes[0]["destSize"], 1_000);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_existence_checks_look_in_the_parent_a_dot_dot_names() {
    let (demo, _events) = demo();
    for command in ["path_exists", "destination_exists"] {
        for (path, there) in [
            ("/Users/you/Documents/../a.txt", true),
            ("/Users/you/Documents/../only here.txt", false),
            ("~/Documents/../a.txt", true),
        ] {
            let answer = call(&demo, command, json!({ "volumeId": "root", "path": path })).await;
            assert_eq!(answer, json!({ "data": there, "timedOut": false }), "{command} {path}");
        }
    }
}

/// The write access is the parent's: asked of a volume whose `locked` folder is the only one
/// that takes writes, so the folder before the `..` would answer otherwise.
#[tokio::test(flavor = "multi_thread")]
async fn the_write_access_is_the_parents() {
    let (demo, _events) = demo();
    let volume = InMemoryVolume::new("Drive").with_write_access_under("/open", WriteAccess::Writable);
    demo.operations().register_volume("drive", Arc::new(volume));
    for (dest, access) in [
        ("/open", WriteAccess::Writable),
        ("/open/..", WriteAccess::Unknown),
        ("/elsewhere/../open", WriteAccess::Writable),
    ] {
        let answer = call(
            &demo,
            "destination_write_access",
            json!({ "destVolumeId": "drive", "destPath": dest }),
        )
        .await;
        assert_eq!(answer, json!(access), "{dest}");
    }
}

/// Only the destination box is typed by a person: a `..` in a source is still refused.
#[tokio::test(flavor = "multi_thread")]
async fn a_dot_dot_in_a_source_is_still_refused() {
    let (demo, events) = demo();
    for command in ["copy_between_volumes", "move_between_volumes"] {
        let refused = demo
            .invoke(
                command,
                move_args("/Users/you/Documents/../a.txt", "/Users/you/Documents"),
            )
            .await
            .expect_err("no row spells a `..`");
        assert_eq!(refused["type"], "io_error", "{refused}");
    }
    assert_eq!(events.count("write-complete"), 0);
}
