//! `compare_folders`: counts, paging, the budget cut, an unreadable folder, and a missing place, over
//! in-memory volumes in the app's volume manager (the sync cells' rig).

use cmdr_sync::classify::classify;
use cmdr_sync::model::{CompareOptions, NodeKind, SyncNode, SyncTreeBuilder};
use tokio_util::sync::CancellationToken;

use crate::sync::test_support::Disk;
use cmdr_fs::location::Location;
use cmdr_tools::testing::actions::ToolResult;
use cmdr_tools::testing::actions::compare::*;
use cmdr_tools::testing::from_app::Comparison;
use cmdr_tools::testing::policy::ToolCtx;
use serde_json::{Value, json};
use std::time::Duration;

fn ctx() -> ToolCtx {
    ToolCtx::external(CancellationToken::new())
}

async fn run(params: Value) -> ToolResult {
    let app = tauri::test::mock_app();
    execute_compare_folders(app.handle(), &ctx(), &params).await
}

fn place(disk: &Disk, path: &str) -> Value {
    json!({ "volumeId": disk.id, "path": path })
}

fn node(name: &str, kind: NodeKind, size: Option<u64>, mtime: Option<u64>) -> SyncNode {
    SyncNode {
        name: name.to_string(),
        kind,
        size,
        mtime,
    }
}

/// One side holding `a.txt` (the same on both), and one file only it has.
async fn two_trees() -> (Disk, Disk) {
    let (l, r) = (Disk::new("cmp-l"), Disk::new("cmp-r"));
    // Same on both.
    l.file("/l/a.txt", b"0123456789", 1_000).await;
    r.file("/r/a.txt", b"0123456789", 1_000).await;
    // Only on one side each.
    l.file("/l/b.txt", b"left", 1_000).await;
    r.file("/r/d.txt", b"right", 1_000).await;
    // The left copy is newer.
    l.file("/l/c.txt", b"12345", 5_000).await;
    r.file("/r/c.txt", b"12345", 1_000).await;
    // Same time, another size.
    l.file("/l/e.txt", b"12345", 1_000).await;
    r.file("/r/e.txt", b"123456", 1_000).await;
    // A folder both sides have, holding the same file.
    l.file("/l/sub/inner.txt", b"x", 1_000).await;
    r.file("/r/sub/inner.txt", b"x", 1_000).await;
    (l, r)
}

#[tokio::test]
async fn it_counts_each_verdict_and_lists_what_differs() {
    let (l, r) = two_trees().await;
    let answer = run(json!({ "left": place(&l, "/l"), "right": place(&r, "/r") }))
        .await
        .expect("an answer");

    assert_eq!(answer["comparison"], "done", "{answer}");
    assert_eq!(
        answer["counts"],
        json!({
            "leftOnly": 1, "rightOnly": 1, "equal": 2, "leftNewer": 1,
            "rightNewer": 0, "differs": 1, "typeConflict": 0, "unknown": 0
        }),
        "the shared folder `sub` isn't an item of its own: {answer}"
    );
    assert_eq!(answer["left"]["location"]["volumeId"], json!(l.id));
    assert_eq!(answer["right"]["location"]["path"], "/r");
    assert_eq!(answer["toleranceSecs"], 2);
    assert_eq!(answer["compareBy"], "dateAndSize");
    assert_eq!(answer["unreadable"]["count"], 0);

    // Equal rows stay out unless asked for.
    let rows = answer["rows"].as_array().expect("rows");
    let seen: Vec<(&str, &str)> = rows
        .iter()
        .map(|row| {
            (
                row["path"].as_str().unwrap_or_default(),
                row["verdict"].as_str().unwrap_or_default(),
            )
        })
        .collect();
    assert_eq!(
        seen,
        vec![
            ("b.txt", "leftOnly"),
            ("c.txt", "leftNewer"),
            ("e.txt", "differs"),
            ("d.txt", "rightOnly"),
        ],
        "the pairs' own order: names both sides hold first, then the right's own"
    );
    assert_eq!(
        (answer["total"].as_u64(), answer["returned"].as_u64()),
        (Some(4), Some(4))
    );
    assert_eq!(answer["truncated"], false);
    assert_eq!(rows[0]["left"]["size"], 4);
    assert_eq!(rows[0]["left"]["sizeHuman"], "4 B");
    assert!(rows[0]["right"].is_null(), "{}", rows[0]);
}

#[tokio::test]
async fn a_size_only_comparison_ignores_dates() {
    let (l, r) = two_trees().await;
    let answer = run(json!({
        "left": place(&l, "/l"), "right": place(&r, "/r"), "compareBy": "sizeOnly"
    }))
    .await
    .expect("an answer");

    assert_eq!(answer["compareBy"], "sizeOnly");
    assert_eq!(answer["counts"]["leftNewer"], 0, "{answer}");
    assert_eq!(answer["counts"]["differs"], 1, "only e.txt's size differs: {answer}");
}

#[tokio::test]
async fn the_verdicts_param_picks_the_rows_and_subfolders_false_stays_at_the_top() {
    let (l, r) = two_trees().await;
    let answer = run(json!({
        "left": place(&l, "/l"), "right": place(&r, "/r"),
        "verdicts": ["equal"], "subfolders": false
    }))
    .await
    .expect("an answer");

    let paths: Vec<&str> = answer["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .filter_map(|row| row["path"].as_str())
        .collect();
    assert_eq!(paths, vec!["a.txt"], "sub/inner.txt wasn't read: {answer}");
    assert_eq!(answer["subfolders"], false);
}

#[tokio::test]
async fn rows_page_with_totals_and_a_next_offset() {
    let (l, r) = (Disk::new("page-l"), Disk::new("page-r"));
    for i in 0..5 {
        l.file(&format!("/l/f{i}.txt"), b"x", 1_000).await;
    }
    r.dir("/r").await;
    let ask = |offset: u64| json!({ "left": place(&l, "/l"), "right": place(&r, "/r"), "limit": 2, "offset": offset });

    let first = run(ask(0)).await.expect("page one");
    assert_eq!(
        (first["total"].as_u64(), first["returned"].as_u64()),
        (Some(5), Some(2))
    );
    assert_eq!(first["truncated"], true);
    assert_eq!(first["nextOffset"], 2);
    assert_eq!(first["counts"]["leftOnly"], 5, "counts cover every row, not the page");

    let last = run(ask(4)).await.expect("the last page");
    assert_eq!(last["returned"], 1);
    assert_eq!(last["rows"][0]["path"], "f4.txt");
    assert_eq!(last["truncated"], false);
    assert!(last.get("nextOffset").is_none(), "{last}");
}

#[tokio::test]
async fn a_page_that_outgrows_the_result_budget_is_cut_and_says_so() {
    let (l, r) = (Disk::new("big-l"), Disk::new("big-r"));
    let long = "n".repeat(200);
    for i in 0..500 {
        l.file(&format!("/l/{long}{i:03}.txt"), b"x", 1_000).await;
    }
    r.dir("/r").await;
    let answer = run(json!({ "left": place(&l, "/l"), "right": place(&r, "/r"), "limit": 500 }))
        .await
        .expect("an answer");

    let returned = answer["returned"].as_u64().expect("returned");
    assert_eq!(answer["total"], 500);
    assert!(returned < 500, "the budget cut the page: {returned}");
    assert_eq!(answer["truncated"], true);
    assert_eq!(
        answer["nextOffset"], returned,
        "the next page starts where this one stopped"
    );
}

#[tokio::test]
async fn an_unreadable_folder_is_unknown_and_counted_never_empty() {
    // A side's folder the walk couldn't list: built by hand, since the in-memory volume lists everything.
    let mut left = SyncTreeBuilder::new();
    let root = left.tree().root();
    let ids = left
        .add_children(
            root,
            vec![
                node("locked", NodeKind::Dir, None, None),
                node("ok.txt", NodeKind::File, Some(3), Some(1_000)),
            ],
        )
        .expect("children");
    let locked = ids.into_iter().next().expect("the folder");
    left.mark_unreadable(locked).expect("marked");
    let mut right = SyncTreeBuilder::new();
    let right_root = right.tree().root();
    let ids = right
        .add_children(
            right_root,
            vec![
                node("locked", NodeKind::Dir, None, None),
                node("ok.txt", NodeKind::File, Some(3), Some(1_000)),
            ],
        )
        .expect("children");
    let locked_right = ids.into_iter().next().expect("the folder");
    right
        .add_children(
            locked_right,
            vec![node("inside.txt", NodeKind::File, Some(1), Some(1_000))],
        )
        .expect("children");
    let (left, right) = (left.build(), right.build());
    let pairs = classify(&left, &right, &CompareOptions::default());
    let done = Comparison { left, right, pairs };
    let request = CompareRequest::from_params(&json!({})).expect("defaults");
    let place = |path: &str| Location {
        volume_id: "v".to_string(),
        path: path.to_string(),
    };

    let answer = shape(&done, &request, &place("/l"), &place("/r")).expect("an answer");

    assert_eq!(answer["unreadable"]["count"], 1, "{answer}");
    assert_eq!(
        answer["unreadable"]["paths"],
        json!([{ "side": "left", "path": "locked" }])
    );
    assert_eq!(
        answer["counts"]["unknown"], 2,
        "the folder and what's under it are unknown: {answer}"
    );
    assert_eq!(
        answer["counts"]["rightOnly"], 0,
        "never the right-only a mirror would delete: {answer}"
    );
    assert_eq!(answer["rows"][0]["verdict"], "unknown");
}

#[tokio::test]
async fn a_place_that_doesnt_resolve_is_a_typed_miss_naming_the_side() {
    let (l, _r) = two_trees().await;
    let answer = run(json!({
        "left": place(&l, "/l"),
        "right": { "volumeId": "no-such-volume", "path": "/r" }
    }))
    .await
    .expect("a miss is an answer");

    assert_eq!(answer["miss"], "unknownVolume", "{answer}");
    assert_eq!(answer["side"], "right");
    assert!(
        answer.get("counts").is_none(),
        "no counts for ground nothing read: {answer}"
    );
}

#[tokio::test]
async fn a_folder_that_isnt_there_is_a_typed_miss_not_an_empty_comparison() {
    let (l, r) = two_trees().await;
    let answer = run(json!({ "left": place(&l, "/l"), "right": place(&r, "/nowhere") }))
        .await
        .expect("a miss is an answer");

    assert_eq!(answer["miss"], "notFound", "{answer}");
    assert_eq!(answer["side"], "right");
    assert_eq!(answer["location"]["volumeId"], json!(r.id));
}

#[tokio::test]
async fn a_walk_past_its_budget_answers_timed_out_with_no_counts() {
    let (l, r) = two_trees().await;
    let places = (
        Location {
            volume_id: l.id.clone(),
            path: "/l".to_string(),
        },
        Location {
            volume_id: r.id.clone(),
            path: "/r".to_string(),
        },
    );
    let request = CompareRequest::from_params(&json!({})).expect("defaults");

    let answer = run_compare(&places.0, &places.1, &request, &ctx(), Duration::ZERO)
        .await
        .expect("an answer");

    assert_eq!(answer["comparison"], "timedOut", "{answer}");
    assert!(answer.get("counts").is_none(), "{answer}");
}

#[tokio::test]
async fn a_stopped_turn_answers_cancelled() {
    let (l, r) = two_trees().await;
    let places = (
        Location {
            volume_id: l.id.clone(),
            path: "/l".to_string(),
        },
        Location {
            volume_id: r.id.clone(),
            path: "/r".to_string(),
        },
    );
    let request = CompareRequest::from_params(&json!({})).expect("defaults");
    let ctx = ctx();
    ctx.cancel.cancel();

    let answer = run_compare(&places.0, &places.1, &request, &ctx, COMPARE_BUDGET)
        .await
        .expect("an answer");

    assert_eq!(answer["comparison"], "cancelled", "{answer}");
}

#[test]
fn bytes_arent_a_way_to_compare_here() {
    let err = CompareRequest::from_params(&json!({ "compareBy": "content" })).expect_err("content is refused");
    assert!(err.message.contains("sizeOnly"), "{}", err.message);
}

#[test]
fn every_verdict_has_one_token_that_parses_back() {
    for token in [
        "leftOnly",
        "rightOnly",
        "equal",
        "leftNewer",
        "rightNewer",
        "differs",
        "typeConflict",
        "unknown",
    ] {
        let verdict = verdict_of_token(token).expect(token);
        assert_eq!(verdict_token(verdict), token);
    }
}
