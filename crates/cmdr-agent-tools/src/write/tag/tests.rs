//! `tag_items`' cells over a fake `Tags` seam (the app's answer is macOS-only and does real
//! extended-attribute I/O: its own cells pin that). They pin what this crate adds: placing,
//! the one-volume rule, the plan, the initiator, the typed refusals, and the honest answer for
//! partial and empty outcomes.
#![cfg(unix)]

use cmdr_fs::volume::root_volume_id;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use cmdr_operation_log::types::{Initiator, OperationId};
use cmdr_operations::testing::TestOperations;
use serde_json::json;

use super::*;
use crate::host::{Tags, TagsWritten};
use crate::test_support::agent_call;
use crate::write::host_tests::{local_fact, write_host};

/// What the seam was asked, and the answer it gives.
struct Scripted {
    asked: Mutex<Vec<TagChange>>,
    answer: TagsWritten,
}

impl Tags for Scripted {
    fn write<'a>(&'a self, change: TagChange) -> Pin<Box<dyn Future<Output = TagsWritten> + Send + 'a>> {
        self.asked.lock().expect("the log").push(change);
        let answer = self.answer.clone();
        Box::pin(async move { answer })
    }
}

fn scripted(answer: TagsWritten) -> Arc<Scripted> {
    Arc::new(Scripted {
        asked: Mutex::default(),
        answer,
    })
}

fn host_with(tags: Arc<Scripted>) -> (Host, TestOperations) {
    let engine = TestOperations::new();
    engine.register_local_root();
    let host = write_host(
        &engine,
        vec![
            local_fact("root", "/", true),
            local_fact("usb", "/Volumes/usb", true),
            local_fact("nas", "/Volumes/testshare", false),
        ],
        Some(tags),
    );
    (host, engine)
}

fn refused(answer: ToolAnswer) -> (i32, String, Value) {
    let failure = answer.expect_err("a refusal");
    let data = failure.data.clone().expect("a refusal carries data");
    let token = data["refusal"].as_str().expect("a token").to_string();
    (failure.code, token, data)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tag_change_reaches_the_seam_placed_and_credited_to_the_caller() {
    for initiator in [Initiator::Agent, Initiator::AiClient] {
        let tags = scripted(TagsWritten {
            changed: 2,
            operation_id: Some(OperationId::from_wire("op-tag")),
            ..TagsWritten::default()
        });
        let (host, _engine) = host_with(Arc::clone(&tags));
        let ctx = CallCtx {
            initiator,
            ..agent_call()
        };

        let answer = tag_items(
            &host,
            &ctx,
            &json!({ "paths": ["/Users/test/a.txt", "/Users/test/b.txt"], "action": "set", "colors": ["red", "grey"] }),
        )
        .await
        .expect("tagged");

        let asked = tags.asked.lock().expect("the log");
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].initiator, initiator, "every write passes its initiator");
        assert_eq!(asked[0].volume_id, root_volume_id());
        assert_eq!(asked[0].paths, ["/Users/test/a.txt", "/Users/test/b.txt"]);
        assert_eq!(asked[0].action, TagAction::Set);
        assert_eq!(
            asked[0].colors,
            [TagColor::Red, TagColor::Gray],
            "`grey` is accepted for `gray`"
        );
        assert_eq!(answer["tagged"], 2);
        assert_eq!(answer["operationId"], "op-tag");
        assert_eq!(answer["note"], "operations_rollback undoes it.");
        assert_eq!(answer["colors"], json!(["red", "gray"]));
        assert_eq!(answer["reversibility"], json!({ "verdict": "fullyRollbackable" }));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dry_run_asks_the_seam_nothing() {
    let tags = scripted(TagsWritten::default());
    let (host, _engine) = host_with(Arc::clone(&tags));

    let answer = tag_items(
        &host,
        &agent_call(),
        &json!({ "paths": ["/Users/test/a.txt"], "action": "toggle", "colors": ["blue"], "dryRun": true }),
    )
    .await
    .expect("a dry run answers");

    assert!(tags.asked.lock().expect("the log").is_empty(), "nothing was written");
    assert_eq!(answer["dryRun"], true);
    assert_eq!(answer["wouldTag"], 1);
    assert_eq!(
        answer["sources"],
        json!([{ "volumeId": "root", "path": "/Users/test/a.txt" }])
    );
    assert_eq!(answer["truncated"], false);
    assert_eq!(answer["reversibility"], json!({ "verdict": "fullyRollbackable" }));
}

#[tokio::test(flavor = "multi_thread")]
async fn paths_on_two_volumes_refuse_naming_the_groups() {
    let tags = scripted(TagsWritten::default());
    let (host, _engine) = host_with(Arc::clone(&tags));

    let (code, token, data) = refused(
        tag_items(
            &host,
            &agent_call(),
            &json!({ "paths": ["/Users/test/a.txt", "/Volumes/usb/b.txt"], "action": "clear" }),
        )
        .await,
    );

    assert_eq!((code, token.as_str()), (-32602, "sourcesSpanVolumes"));
    let groups = data["groups"].as_array().expect("groups");
    assert_eq!(groups.len(), 2);
    assert_eq!(
        (groups[0]["volumeId"].as_str(), groups[0]["count"].as_u64()),
        (Some("root"), Some(1))
    );
    assert_eq!(groups[1]["volumeId"], "usb");
    assert!(tags.asked.lock().expect("the log").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_path_that_cant_be_placed_is_a_miss_on_the_source() {
    let tags = scripted(TagsWritten::default());
    let (host, _engine) = host_with(Arc::clone(&tags));

    let answer = tag_items(
        &host,
        &agent_call(),
        &json!({ "paths": ["/Volumes/testshare/a.txt"], "volumeId": "nas", "action": "clear" }),
    )
    .await
    .expect("a miss is an answer");

    assert_eq!(
        (answer["miss"].as_str(), answer["side"].as_str()),
        (Some("volumeNotConnected"), Some("source"))
    );
    assert!(tags.asked.lock().expect("the log").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_colors_must_fit_the_action() {
    let (host, _engine) = host_with(scripted(TagsWritten::default()));
    let call = |params: Value| {
        let host = &host;
        async move { tag_items(host, &agent_call(), &params).await }
    };

    let (_, token, data) = refused(call(json!({ "paths": ["/a"], "action": "set" })).await);
    assert_eq!(
        (token.as_str(), data["field"].as_str()),
        ("invalidParams", Some("colors"))
    );
    let (_, token, data) = refused(call(json!({ "paths": ["/a"], "action": "toggle", "colors": [] })).await);
    assert_eq!(
        (token.as_str(), data["field"].as_str()),
        ("invalidParams", Some("colors"))
    );
    let (_, token, data) = refused(call(json!({ "paths": ["/a"], "action": "clear", "colors": ["red"] })).await);
    assert_eq!(
        (token.as_str(), data["field"].as_str()),
        ("invalidParams", Some("colors"))
    );
    let (_, token, data) = refused(call(json!({ "paths": ["/a"], "action": "set", "colors": ["mauve"] })).await);
    assert_eq!(
        (token.as_str(), data["field"].as_str()),
        ("invalidParams", Some("colors[0]"))
    );
    let (_, token, data) = refused(call(json!({ "paths": [], "action": "clear" })).await);
    assert_eq!(
        (token.as_str(), data["field"].as_str()),
        ("invalidParams", Some("paths"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_tagged_is_a_refusal_never_an_ok() {
    let tags = scripted(TagsWritten {
        skipped: vec![TagSkip {
            path: "/Users/test/a.txt".into(),
            reason: TagSkipReason::Undecodable,
        }],
        ..TagsWritten::default()
    });
    let (host, _engine) = host_with(tags);

    let (code, token, data) = refused(
        tag_items(
            &host,
            &agent_call(),
            &json!({ "paths": ["/Users/test/a.txt"], "action": "clear" }),
        )
        .await,
    );

    assert_eq!((code, token.as_str()), (-32602, "nothingTagged"));
    assert_eq!(data["skippedTotal"], 1);
    assert_eq!(
        data["skipped"],
        json!([{ "path": "/Users/test/a.txt", "reason": "undecodable" }])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_partial_write_names_the_skips_and_where_it_stopped() {
    let skipped: Vec<TagSkip> = (0..12)
        .map(|n| TagSkip {
            path: format!("/Users/test/{n}.txt"),
            reason: TagSkipReason::Unreadable,
        })
        .collect();
    let tags = scripted(TagsWritten {
        changed: 1,
        skipped,
        operation_id: Some(OperationId::from_wire("op-part")),
        stopped_at: Some("/Users/test/z.txt".into()),
        ..TagsWritten::default()
    });
    let (host, _engine) = host_with(tags);

    let answer = tag_items(&host, &agent_call(), &json!({ "paths": ["/a"], "action": "clear" }))
        .await
        .expect("a partial write answers");

    assert_eq!(answer["tagged"], 1);
    assert_eq!(
        answer["stoppedAt"], "/Users/test/z.txt",
        "the files before it did change, and are journaled"
    );
    assert_eq!(answer["skipped"].as_array().expect("skipped").len(), 10, "ten named");
    assert_eq!(answer["skippedTotal"], 12, "and the rest counted");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_that_stopped_counts_every_file_it_did_not_tag() {
    let (host, _engine) = host_with(scripted(TagsWritten {
        changed: 1,
        operation_id: Some(OperationId::from_wire("op-part")),
        stopped_at: Some("/Users/test/c.txt".into()),
        ..TagsWritten::default()
    }));
    // `b` had the tags already, so it's neither changed nor left to do.
    let paths = ["a", "b", "c", "d", "e"].map(|name| format!("/Users/test/{name}.txt"));

    let answer = tag_items(&host, &agent_call(), &json!({ "paths": paths, "action": "clear" }))
        .await
        .expect("a partial write answers");

    assert_eq!(answer["notTagged"], 3);
    assert!(answer["next"].is_string());
}

/// The first write is refused, so nothing changed. But when the share left in the middle of it, the
/// file may hold the new tags, and the history has an operation to undo it with: "nothing changed"
/// would be a guess, and would keep the operation from the caller.
#[tokio::test(flavor = "multi_thread")]
async fn a_first_write_in_doubt_is_never_called_unchanged() {
    let stopped = TagsWritten {
        stopped_at: Some("/Users/test/a.txt".into()),
        ..TagsWritten::default()
    };
    let call = json!({ "paths": ["/Users/test/a.txt"], "action": "clear" });

    let (host, _engine) = host_with(scripted(stopped.clone()));
    let failure = tag_items(&host, &agent_call(), &call).await.expect_err("refused");
    assert!(failure.message.contains("nothing changed"), "{}", failure.message); // allowed-error-string-match: the sentence is the subject

    let (host, _engine) = host_with(scripted(TagsWritten {
        operation_id: Some(OperationId::from_wire("op-doubt")),
        ..stopped
    }));
    let answer = tag_items(&host, &agent_call(), &call).await.expect("an answer");
    assert_eq!(answer["tagged"], 0);
    assert_eq!(answer["stoppedAt"], "/Users/test/a.txt");
    assert_eq!(answer["operationId"], "op-doubt");
}

#[tokio::test(flavor = "multi_thread")]
async fn files_already_as_asked_are_said_so_and_journal_nothing() {
    let (host, _engine) = host_with(scripted(TagsWritten {
        unchanged: 3,
        ..TagsWritten::default()
    }));

    let answer = tag_items(&host, &agent_call(), &json!({ "paths": ["/a"], "action": "clear" }))
        .await
        .expect("answers");

    assert_eq!(
        (answer["tagged"].as_u64(), answer["alreadyAsAsked"].as_u64()),
        (Some(0), Some(3))
    );
    assert!(answer.get("operationId").is_none(), "no row, so nothing to roll back");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_without_tags_says_so() {
    let engine = TestOperations::new();
    let host = write_host(&engine, vec![local_fact("root", "/", true)], None);

    let (code, token, data) =
        refused(tag_items(&host, &agent_call(), &json!({ "paths": ["/a"], "action": "clear" })).await);

    assert_eq!(
        (code, token.as_str(), data["seam"].as_str()),
        (-32603, "unavailable", Some("tags"))
    );
}

#[test]
fn the_schema_bounds_the_paths_and_names_the_colors() {
    let schema = crate::schemas::tag_items();
    assert_eq!(schema["properties"]["paths"]["minItems"], 1);
    assert_eq!(schema["properties"]["paths"]["maxItems"], MAX_PATHS);
    assert_eq!(
        schema["properties"]["action"]["enum"],
        json!(["set", "toggle", "clear"])
    );
    assert_eq!(
        schema["properties"]["colors"]["items"]["enum"],
        json!(["red", "orange", "yellow", "green", "blue", "purple", "gray"])
    );
    assert_eq!(schema["required"], json!(["paths", "action"]));
}

#[test]
fn every_refusal_has_a_token_and_a_sentence() {
    for variant in TagRefusal::every_variant() {
        let data = wire(&variant);
        assert!(data["refusal"].as_str().is_some());
        assert!(!variant.message().is_empty());
    }
}

/// The schema says 200 and serde doesn't enforce it, so `run` counts before a path is placed.
#[tokio::test(flavor = "multi_thread")]
async fn more_than_the_most_paths_refuses_before_anything_is_placed_or_written() {
    let tags = scripted(TagsWritten::default());
    let (host, _engine) = host_with(Arc::clone(&tags));
    let paths = |n: usize| -> Vec<String> { (0..n).map(|i| format!("/Users/test/{i}.txt")).collect() };

    let (code, token, data) = refused(
        tag_items(
            &host,
            &agent_call(),
            &json!({ "paths": paths(MAX_PATHS + 1), "action": "clear" }),
        )
        .await,
    );
    assert_eq!(
        (code, token.as_str(), data["field"].as_str()),
        (-32602, "invalidParams", Some("paths"))
    );
    assert!(tags.asked.lock().expect("the log").is_empty());

    tag_items(
        &host,
        &agent_call(),
        &json!({ "paths": paths(MAX_PATHS), "action": "clear" }),
    )
    .await
    .expect("exactly the most is fine");
    assert_eq!(tags.asked.lock().expect("the log")[0].paths.len(), MAX_PATHS);
}
