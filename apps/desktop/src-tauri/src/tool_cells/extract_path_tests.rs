//! `extract_archive` over the app's real rules: a real zip read through the app's own volume
//! routing (the archive volume the volume manager mints), the real `ContentGate` and engine hook,
//! and `operation_status` reading what stayed behind. An archive is hostile input, so each cell
//! names an entry an attacker would write. The tool's own cells (the crate's gate in miniature,
//! limits, encrypted 7z and tar) are `cmdr-agent-tools`' `write/extract/tests.rs`.
#![cfg(unix)]

use cmdr_agent_tools::write::extract_archive;
use cmdr_archive::test_fixtures::{
    build_zip, build_zipcrypto_zip, encrypted_entry, patch_equal_len, plain_entry, stored,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{
    Rig, app_with_window, call_agreed_to, land_in_the_ring, names_in, person_saying_yes_after, rig as new_rig,
};
use cmdr_tools::testing::ask::{AskFacts, AskPlan, PathWriteAction, gate};
use cmdr_tools::testing::ask_plans::extract_plan;

impl Rig {
    /// A zip of `entries` as `name` in the scratch folder, and the params that extract it into
    /// `destination`.
    fn zipped(&self, name: &str, bytes: &[u8], destination: &str) -> Value {
        std::fs::write(self.root.join(name), bytes).expect("an archive");
        json!({ "path": self.path(name), "destination": self.path(destination) })
    }
}

/// What the status of the rig's one operation says was left out, as `(path under the archive's
/// folder, reason kind)`, sorted.
async fn left_out(rig: &Rig, started: &Value) -> Vec<(String, String)> {
    land_in_the_ring(rig);
    let status = cmdr_agent_tools::jobs::operation_status(
        &rig.host,
        &call_agreed_to(None),
        &json!({ "operationId": started["operationId"] }),
    )
    .await
    .expect("an answer");
    let mut left: Vec<(String, String)> = status["outcome"]["leftOut"]["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| {
            (
                item["path"].as_str().expect("a path").to_string(),
                item["reason"]["kind"].as_str().expect("a kind").to_string(),
            )
        })
        .collect();
    left.sort();
    left
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ordinary_extract_through_the_apps_own_archive_routing_lands_the_entries() {
    let rig = new_rig("extract-ordinary");
    rig.dir("out");
    let params = rig.zipped(
        "photos.zip",
        &build_zip(&[
            stored("top.txt", "t"),
            stored("docs/a.txt", "a"),
            stored("docs/sub/b.txt", "b"),
        ]),
        "out",
    );
    let started = extract_archive(&rig.host, &call_agreed_to(None), &params)
        .await
        .expect("it starts");
    rig.settled().await;
    rig.settled().await;
    assert_eq!(names_in(&rig.root.join("out")), ["docs", "top.txt"]);
    assert_eq!(
        std::fs::read_to_string(rig.root.join("out/docs/sub/b.txt")).expect("read"),
        "b"
    );
    assert!(left_out(&rig, &started).await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dotdot_member_and_an_absolute_member_land_nowhere_outside_the_destination() {
    let rig = new_rig("extract-slip");
    rig.dir("box/out");
    let mut bytes = build_zip(&[
        stored("ok.txt", "fine"),
        stored("xxxxxxxxxxxxxx", "escapes"),
        stored("yyyyyyyyyyyyy", "absolute"),
    ]);
    patch_equal_len(&mut bytes, b"xxxxxxxxxxxxxx", b"../../evil.txt");
    patch_equal_len(&mut bytes, b"yyyyyyyyyyyyy", b"/tmp/abs-evil");
    let params = rig.zipped("hostile.zip", &bytes, "box/out");
    let started = extract_archive(&rig.host, &call_agreed_to(None), &params)
        .await
        .expect("the rest extracts");
    assert_eq!(started["archiveEntriesRejected"], 1, "{started}");
    rig.settled().await;

    for escaped in ["box/evil.txt", "evil.txt", "box/out/../evil.txt"] {
        assert!(!rig.root.join(escaped).exists(), "{escaped} must not exist");
    }
    assert!(
        !std::path::Path::new("/tmp/abs-evil").exists(),
        "an absolute name never lands at the real path"
    );
    assert_eq!(
        names_in(&rig.root.join("box/out")),
        ["ok.txt", "tmp"],
        "the absolute name reads as relative"
    );
    assert!(rig.root.join("box/out/tmp/abs-evil").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nested_entries_named_into_credentials_stay_in_the_archive_whatever_their_case_and_are_reported() {
    let rig = new_rig("extract-nested-protected");
    rig.dir("out");
    let params = rig.zipped(
        "kit.zip",
        &build_zip(&[
            stored("kit/ok.txt", "fine"),
            stored("kit/.ssh/authorized_keys", "ssh-ed25519 attacker"),
            stored("kit/.SSH/authorized_keys", "ssh-ed25519 attacker"),
            stored("kit/.env", "TOKEN=x"),
        ]),
        "out",
    );
    let started = extract_archive(&rig.host, &call_agreed_to(None), &params)
        .await
        .expect("it starts");
    rig.settled().await;

    assert_eq!(
        names_in(&rig.root.join("out/kit")),
        ["ok.txt"],
        "only the clean entry landed: the `.ssh`, its upper-case twin, and `.env` stayed behind"
    );
    let left = left_out(&rig, &started).await;
    let kinds: Vec<&str> = left.iter().map(|(_, kind)| kind.as_str()).collect();
    assert_eq!(left.len(), 3, "{left:?}");
    assert!(kinds.iter().all(|kind| *kind == "protected"), "{left:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_top_level_entry_named_into_credentials_refuses_whatever_its_case() {
    for name in [".ssh", ".SSH"] {
        let rig = new_rig("extract-top-protected");
        rig.dir("out");
        let params = rig.zipped(
            "kit.zip",
            &build_zip(&[stored("ok.txt", "fine"), stored(format!("{name}/authorized_keys"), "k")]),
            "out",
        );
        let failure = extract_archive(&rig.host, &call_agreed_to(None), &params)
            .await
            .expect_err("a protected entry refuses");
        let data = failure.data.expect("data");
        assert_eq!(data["refusal"], "protected", "{name}: {data}");
        assert!(names_in(&rig.root.join("out")).is_empty(), "{name}: nothing landed");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_entry_that_lands_in_an_autostart_place_stays_in_the_archive_and_a_merge_into_one_needs_a_person() {
    // A `LaunchAgents` folder under `Library`, extracted into a home with no `Library`: the entry
    // is judged where it lands and left out. Into a home that HAS one, the folder merges into
    // autostart ground, which needs a person, and direct mode has none.
    let rig = new_rig("extract-autostart");
    rig.dir("Users/someone");
    let params = rig.zipped(
        "kit.zip",
        &build_zip(&[
            stored("Library/keep.txt", "k"),
            stored("Library/LaunchAgents/x.plist", "run me"),
        ]),
        "Users/someone",
    );
    let started = extract_archive(&rig.host, &call_agreed_to(None), &params)
        .await
        .expect("the rest extracts");
    rig.settled().await;
    assert_eq!(names_in(&rig.root.join("Users/someone/Library")), ["keep.txt"]);
    let left = left_out(&rig, &started).await;
    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!(left[0].1, "protected");

    let rig = new_rig("extract-autostart-merge");
    rig.make("Users/someone/Library/LaunchAgents/keep.plist", "mine");
    let params = rig.zipped(
        "kit.zip",
        &build_zip(&[stored("Library/LaunchAgents/x.plist", "run me")]),
        "Users/someone",
    );
    let failure = extract_archive(&rig.host, &call_agreed_to(None), &params)
        .await
        .expect_err("nobody to ask");
    assert_eq!(failure.data.expect("data")["refusal"], "needsPerson");
    assert_eq!(
        names_in(&rig.root.join("Users/someone/Library/LaunchAgents")),
        ["keep.plist"]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_encrypted_entry_refuses_through_the_apps_real_archive_volume() {
    let rig = new_rig("extract-encrypted");
    rig.dir("out");
    let params = rig.zipped(
        "locked.zip",
        &build_zipcrypto_zip(
            &[plain_entry("open.txt", "x"), encrypted_entry("secret.txt", "y")],
            "pw",
        ),
        "out",
    );
    let failure = extract_archive(&rig.host, &call_agreed_to(None), &params)
        .await
        .expect_err("a refusal");
    assert_eq!(failure.data.expect("data")["refusal"], "encrypted");
    assert!(names_in(&rig.root.join("out")).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_question_names_the_archive_its_entries_come_from_and_a_yes_runs_that_extract() {
    let rig = new_rig("extract-ask");
    rig.dir("out");
    let params = rig.zipped(
        "kit.zip",
        &build_zip(&[stored("a.txt", "a"), stored("docs/b.txt", "b")]),
        "out",
    );
    let app = app_with_window();
    let cancel = CancellationToken::new();
    let saw = person_saying_yes_after(&app, || {});
    let facts = gate(
        app.handle(),
        cmdr_operation_log::types::Initiator::AiClient,
        &cancel,
        || extract_plan(&rig.host, &params, &cancel),
    )
    .await
    .expect("a yes");
    assert_eq!(*saw.lock().expect("no poison"), 1, "one question went up");
    let Some(AskFacts::PathWrite {
        action: PathWriteAction::Copy,
        item_count: 2,
        items,
        ..
    }) = &facts
    else {
        panic!("a copy question over the archive's two top-level entries: {facts:?}");
    };
    assert!(
        items.iter().all(|item| item.folder.ends_with("kit.zip")),
        "the person reads where the entries come from: {items:?}"
    );

    let started = extract_archive(&rig.host, &call_agreed_to(facts), &params)
        .await
        .expect("it starts");
    assert_eq!(started["started"], "extract");
    rig.settled().await;
    assert_eq!(names_in(&rig.root.join("out")), ["a.txt", "docs"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refusal_at_the_plan_goes_up_as_a_refusal_with_no_question() {
    let rig = new_rig("extract-ask-refuse");
    rig.dir("out");
    let params = rig.zipped(
        "locked.zip",
        &build_zipcrypto_zip(&[encrypted_entry("secret.txt", "y")], "pw"),
        "out",
    );
    let AskPlan::Refuse(error) = extract_plan(&rig.host, &params, &CancellationToken::new()).await else {
        panic!("an encrypted archive refuses at the plan");
    };
    assert_eq!(error.data.as_ref().expect("data")["refusal"], "encrypted");
}
