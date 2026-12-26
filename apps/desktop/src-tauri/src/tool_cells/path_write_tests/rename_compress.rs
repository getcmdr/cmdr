//! `rename_items` and `compress_items` with the app's real rules (the gate, the leave-out hook, the
//! question's facts), and the leave-out through a link above an anchored rule, which copy shares.
#![cfg(unix)]

use std::os::unix::fs::symlink;

use cmdr_agent_tools::write::copy_items;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{Rig, call_agreed_to, names_in, rig};
use cmdr_tools::testing::ask::{AskFacts, AskPlan, PathWriteAction, PathWriteUndo};

// ============================================================================
// `rename_items` and `compress_items`: the app's real rules at both ends
// ============================================================================

/// `rename_items` through the direct door (nobody to ask) over the real rules; the token a refusal carries.
async fn rename_refusal(rig: &Rig, renames: &[(&str, &str)]) -> (String, Value) {
    let params = json!({
        "renames": renames.iter().map(|(path, name)| json!({ "path": rig.path(path), "newName": name })).collect::<Vec<_>>(),
    });
    let failure = cmdr_agent_tools::write::rename_items(&rig.host, &call_agreed_to(None), &params)
        .await
        .expect_err("a refusal");
    let data = failure.data.clone().expect("data");
    (data["refusal"].as_str().expect("a token").to_string(), data)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rename_items_refuses_credentials_leaving_and_names_landing_in_protected_places() {
    let rig = rig("rename-items-gate");
    rig.make("home/.aws/credentials", "secret");
    rig.make("home/notes.txt", "plain");
    rig.make("home/Library/LaunchAgents/job.plist", "runs later");
    // `~/.aws` renamed out puts credentials where `inspect_file` reads them.
    assert_eq!(rename_refusal(&rig, &[("home/.aws", "aws")]).await.0, "protected");
    // Into a credentials name, in any spelling of its case or Unicode form the volume would open as one name.
    for name in [".aws", ".AWS", ".ssh", ".SSH", ".gnupg"] {
        let (token, data) = rename_refusal(&rig, &[("home/notes.txt", name)]).await;
        assert_eq!(
            (token.as_str(), data["kind"].as_str()),
            ("writeProtected", Some("credentials")),
            "{name}"
        );
    }
    // Inside a place programs start from: a new name there changes what runs.
    let (token, data) = rename_refusal(&rig, &[("home/Library/LaunchAgents/job.plist", "other.plist")]).await;
    assert_eq!(
        (token.as_str(), data["kind"].as_str()),
        ("writeProtected", Some("autostart"))
    );
    assert_eq!(names_in(&rig.root.join("home")), [".aws", "Library", "notes.txt"]);
    assert!(rig.root.join("home/Library/LaunchAgents/job.plist").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rename_is_asked_about_with_each_old_name_beside_its_new_one() {
    let rig = rig("rename-items-ask");
    rig.make("docs/a.txt", "a");
    let params = json!({ "renames": [{ "path": rig.path("docs/a.txt"), "newName": "b.txt" }] });
    let planned = cmdr_agent_tools::write::plan_rename(&rig.host, &params, &CancellationToken::new()).await;
    let AskPlan::Ask(AskFacts::PathWrite {
        action,
        items,
        shown_destination,
        undo,
        ..
    }) = cmdr_tools::testing::ask_plans::ask_about(planned).await
    else {
        panic!("a question")
    };
    assert_eq!(
        (action, shown_destination, undo),
        (PathWriteAction::Rename, None, PathWriteUndo::Yes)
    );
    assert_eq!(
        items
            .iter()
            .map(|item| (item.name.as_str(), item.new_name.as_deref()))
            .collect::<Vec<_>>(),
        [("a.txt", Some("b.txt"))]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn compress_items_leaves_protected_entries_out_of_the_archive_and_counts_them() {
    let rig = rig("compress-items-leave-out");
    rig.make("proj/a.txt", "mine");
    rig.make("proj/.env", "TOKEN=1");
    rig.make("proj/.ssh/id_rsa", "private");
    rig.dir("out");
    let params = json!({ "paths": [rig.path("proj")], "destination": rig.path("out/proj.zip") });
    let answer = cmdr_agent_tools::write::compress_items(&rig.host, &call_agreed_to(None), &params)
        .await
        .expect("it starts");
    assert_eq!(answer["started"], "compress");
    let skipped = rig.settled().await.expect("a skip list");
    assert_eq!(skipped.total, 2, "`.env` and `.ssh`, each counted");
    let archive = std::fs::read(rig.root.join("out/proj.zip")).expect("an archive");
    let holds = |name: &str| archive.windows(name.len()).any(|window| window == name.as_bytes());
    assert!(holds("proj/a.txt") && !holds(".env") && !holds("id_rsa"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn compress_items_never_writes_an_archive_into_credentials_or_over_an_archive() {
    let rig = rig("compress-items-target");
    rig.make("docs/a.txt", "a");
    rig.dir("home/.ssh");
    rig.make("out/there.zip", "precious");
    for (destination, token) in [
        ("home/.ssh/a.zip", "writeProtected"),
        ("out/there.zip", "destinationExists"),
    ] {
        let params = json!({ "paths": [rig.path("docs")], "destination": rig.path(destination) });
        let failure = cmdr_agent_tools::write::compress_items(&rig.host, &call_agreed_to(None), &params)
            .await
            .expect_err("a refusal");
        assert_eq!(failure.data.expect("data")["refusal"], token, "{destination}");
    }
    assert!(names_in(&rig.root.join("home/.ssh")).is_empty());
    assert_eq!(
        std::fs::read_to_string(rig.root.join("out/there.zip")).expect("read"),
        "precious"
    );
}
// ============================================================================
// A link above an anchored rule: the leave-out judges the physical spelling too
// ============================================================================

/// `links/v` is a link to `home/.var`, and `links/v/app` holds a Firefox profile: its rule is anchored
/// (`.var/app/org.mozilla.firefox`), so the lexical spelling `links/v/app/org.mozilla.firefox/…`
/// matches no rule, and the source `links/v/app` itself passes the source gate (it sits ABOVE the anchor).
fn rig_with_a_link_above_a_profile(label: &str) -> Rig {
    let rig = rig(label);
    rig.make("home/.var/app/org.mozilla.firefox/prof/cookies.sqlite", "cookies");
    rig.make("home/.var/app/ok/notes.txt", "mine");
    rig.dir("links");
    symlink(rig.root.join("home/.var"), rig.root.join("links/v")).expect("a link");
    rig.dir("out");
    rig
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn compress_items_through_a_link_above_a_browser_profile_leaves_the_profile_out() {
    let rig = rig_with_a_link_above_a_profile("compress-link-above-anchor");
    let params = json!({ "paths": [rig.path("links/v/app")], "destination": rig.path("out/va.zip") });
    cmdr_agent_tools::write::compress_items(&rig.host, &call_agreed_to(None), &params)
        .await
        .expect("the source sits above the anchor, so it passes");
    let skipped = rig.settled().await.expect("a skip list");
    assert_eq!(skipped.total, 1, "the Firefox profile folder, counted");
    let archive = std::fs::read(rig.root.join("out/va.zip")).expect("an archive");
    let holds = |name: &str| archive.windows(name.len()).any(|window| window == name.as_bytes());
    assert!(holds("notes.txt"), "the rest rode along");
    assert!(
        !holds("cookies.sqlite") && !holds("org.mozilla.firefox"),
        "no cookies in the archive"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn copy_items_through_a_link_above_a_browser_profile_leaves_the_profile_behind() {
    let rig = rig_with_a_link_above_a_profile("copy-link-above-anchor");
    let answer = copy_items(&rig.host, &call_agreed_to(None), &rig.params(&["links/v/app"], "out"))
        .await
        .expect("the source sits above the anchor, so it passes");
    assert_eq!(answer["started"], "copy");
    rig.settled().await;
    assert!(rig.root.join("out/app/ok/notes.txt").exists(), "the rest was copied");
    assert!(
        !rig.root.join("out/app/org.mozilla.firefox").exists(),
        "the profile stayed behind"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn copy_items_into_an_archive_has_no_undo_so_it_needs_a_yes() {
    let rig = rig("copy-into-archive");
    rig.make("docs/a.txt", "a");
    rig.make("docs/b.txt", "b");
    rig.dir("out");
    let made = cmdr_agent_tools::write::compress_items(
        &rig.host,
        &call_agreed_to(None),
        &json!({ "paths": [rig.path("docs/a.txt")], "destination": rig.path("out/a.zip") }),
    )
    .await
    .expect("it starts");
    assert_eq!(made["started"], "compress");
    rig.settled().await;

    // Nobody to ask: the archive would be rewritten with no way back, so nothing is written.
    let params = rig.params(&["docs/b.txt"], "out/a.zip");
    let before = std::fs::read(rig.root.join("out/a.zip")).expect("the archive");
    let failure = copy_items(&rig.host, &call_agreed_to(None), &params)
        .await
        .expect_err("a refusal");
    let data = failure.data.expect("data");
    assert_eq!(data["refusal"], "notUndoable");
    assert_eq!(data["reversibility"]["verdict"], "notRollbackable");
    assert_eq!(std::fs::read(rig.root.join("out/a.zip")).expect("the archive"), before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn copy_items_into_a_link_leaves_out_what_would_land_in_a_folder_not_created_yet() {
    // `links/c` leads to `home/.var`, whose `app` folder doesn't exist: the copy creates it, and the
    // profile folder inside it would land under an anchored rule the link's spelling never shows.
    let rig = rig("copy-landing-link-missing-folder");
    rig.make("t/app/org.mozilla.firefox/prof/cookies.sqlite", "cookies");
    rig.make("t/app/ok/notes.txt", "mine");
    rig.dir("home/.var");
    rig.dir("links");
    symlink(rig.root.join("home/.var"), rig.root.join("links/c")).expect("a link");
    copy_items(&rig.host, &call_agreed_to(None), &rig.params(&["t/app"], "links/c"))
        .await
        .expect("the landing itself passes");
    let skipped = rig.settled().await.expect("a skip list");
    assert_eq!(skipped.total, 1, "the profile folder, counted");
    assert!(rig.root.join("home/.var/app/ok/notes.txt").exists(), "the rest landed");
    assert!(
        !rig.root.join("home/.var/app/org.mozilla.firefox").exists(),
        "nothing planted into the profile's place"
    );
}
