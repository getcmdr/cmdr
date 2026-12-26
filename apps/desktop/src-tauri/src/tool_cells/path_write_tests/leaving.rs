//! `move_items` and `trash_items` with the app's real rules: sources that LEAVE their place, the
//! protected ground refused before any question, and a yes that covers exactly what was shown.
#![cfg(unix)]

use cmdr_agent_tools::write::{TransferKind, move_items, trash_items};
use serde_json::{Value, json};
use tauri::App;
use tauri::test::MockRuntime;
use tokio_util::sync::CancellationToken;

use super::{Rig, app_with_window, asked, call_agreed_to, is_refusal, names_in, person_saying_yes_after, rig};
use cmdr_tools::testing::ask::{AskFacts, gate};
use cmdr_tools::testing::ask_plans::trash_write_plan;

// ============================================================================
// `move_items` and `trash_items`: sources that LEAVE their place, with the app's real rules
// ============================================================================

/// What the question's gate answers for a trash of `paths`.
async fn asked_to_trash(
    app: &App<MockRuntime>,
    rig: &Rig,
    params: &Value,
) -> Result<Option<AskFacts>, cmdr_tools::testing::ToolError> {
    let cancel = CancellationToken::new();
    gate(
        app.handle(),
        cmdr_operation_log::types::Initiator::AiClient,
        &cancel,
        || trash_write_plan(&rig.host, params, &cancel),
    )
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn credentials_and_cmdrs_own_data_are_refused_before_any_question_to_move_or_trash() {
    let rig = rig("leaving-refused");
    rig.make(".aws/credentials", "[default]");
    rig.make("docs/a.txt", "a");
    rig.dir("Users/someone/Library/Application Support/com.veszelovszki.cmdr/ai");
    rig.dir("out");
    let app = app_with_window();
    let saw = person_saying_yes_after(&app, || {});
    for (source, token) in [
        (".aws", "protected"),
        (".aws/credentials", "protected"),
        ("Users/someone/Library/Application Support", "holdsCmdrData"),
        ("Users/someone/Library", "holdsCmdrData"),
    ] {
        let moving = asked(&app, &rig, TransferKind::Move, &rig.params(&[source], "out"))
            .await
            .expect_err("a refusal");
        assert!(is_refusal(&moving, token), "move {source}: {moving:?}");
        let trashing = asked_to_trash(&app, &rig, &json!({ "paths": [rig.path(source)] }))
            .await
            .expect_err("a refusal");
        assert!(is_refusal(&trashing, token), "trash {source}: {trashing:?}");

        // And the tools themselves refuse the same, with nobody asked at all.
        let direct = call_agreed_to(None);
        let moved = move_items(&rig.host, &direct, &rig.params(&[source], "out"))
            .await
            .expect_err("a refusal");
        let trashed = trash_items(&rig.host, &direct, &json!({ "paths": [rig.path(source)] }))
            .await
            .expect_err("a refusal");
        for refusal in [moved, trashed] {
            assert_eq!(refusal.data.expect("data")["refusal"], token, "{source}");
        }
    }
    assert_eq!(*saw.lock().expect("no poison"), 0, "nobody was asked about any of it");
    assert!(rig.root.join(".aws/credentials").exists());
    assert!(
        rig.root
            .join("Users/someone/Library/Application Support/com.veszelovszki.cmdr/ai")
            .exists()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn move_items_runs_only_what_a_person_said_yes_to_and_a_secret_folder_needs_that_yes() {
    let rig = rig("move-items-yes");
    rig.make("proj/a.txt", "a");
    rig.make("proj/deploy/.env", "SECRET=1");
    rig.make("docs/b.txt", "b, which nobody agreed to");
    rig.dir("out");
    let app = app_with_window();
    person_saying_yes_after(&app, || {});
    let shown = rig.params(&["proj"], "out");
    let facts = asked(&app, &rig, TransferKind::Move, &shown).await.expect("a yes");

    // Nobody to ask: a folder holding `.env` needs a person, so nothing moves.
    let unasked = move_items(&rig.host, &call_agreed_to(None), &shown)
        .await
        .expect_err("needs a person");
    assert_eq!(unasked.data.expect("data")["refusal"], "needsPerson");
    assert!(rig.root.join("proj/deploy/.env").exists());

    // The call that arrives names another file; what was shown is what runs.
    let answer = move_items(&rig.host, &call_agreed_to(facts), &rig.params(&["docs/b.txt"], "out"))
        .await
        .expect("it starts");
    assert_eq!(answer["started"], "move");
    rig.settled().await;
    assert_eq!(names_in(&rig.root.join("out")), ["proj"], "what was shown is what ran");
    assert!(rig.root.join("out/proj/deploy/.env").exists(), "moved whole, as agreed");
    assert!(rig.root.join("docs/b.txt").exists());
}

/// Real trash, so macOS only; the cell takes what it trashed back out of the user's Trash.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn trash_items_asks_names_a_secret_folder_and_trashes_it_whole_only_after_a_yes() {
    use super::whys;
    use cmdr_tools::testing::ask::{PathWriteAction, PathWriteCaution};

    let rig = rig("trash-items-yes");
    rig.make("proj/a.txt", "a");
    rig.make("proj/deploy/.env", "SECRET=1");
    let _cleanup = cmdr_operations::testing::TrashCleanup::of(&[rig.root.join("proj")]);
    let app = app_with_window();
    person_saying_yes_after(&app, || {});
    let params = json!({ "paths": [rig.path("proj")] });

    let facts = asked_to_trash(&app, &rig, &params)
        .await
        .expect("a yes")
        .expect("it asked");
    assert!(
        matches!(&facts, AskFacts::PathWrite { action: PathWriteAction::Trash, shown_destination: None, cautions, .. }
            if whys(cautions).contains(&PathWriteCaution::HoldsPrivateData)),
        "a trash has no destination, and says it takes the secret along: {facts:?}"
    );
    let unasked = trash_items(&rig.host, &call_agreed_to(None), &params)
        .await
        .expect_err("nobody was asked");
    assert_eq!(unasked.data.expect("data")["refusal"], "needsPerson");
    assert!(rig.root.join("proj/deploy/.env").exists(), "nothing went unasked");

    let answer = trash_items(&rig.host, &call_agreed_to(Some(facts)), &params)
        .await
        .expect("a yes covers it");
    assert_eq!(answer["started"], "trash");
    rig.settled().await;
    assert!(!rig.root.join("proj").exists(), "trashed whole, as agreed");
}
