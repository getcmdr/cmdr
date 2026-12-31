//! The human gate over an agent's path write, end to end with the app's real rules: the plan a
//! person is asked about, the second read after their yes, and the start that runs from what they
//! agreed to. Real folders, the app's real `ContentGate` and engine hook, a fake person listening
//! on the event the dialog listens on. `copy`, `move`, and `trash` are registered over it.
#![cfg(unix)]

use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::root_volume_id;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmdr_agent_tools::place::{IndexSources, VolumeFact, VolumeFacts, VolumeKind};
use cmdr_agent_tools::write::{TransferKind, copy_items, start_transfer};
use cmdr_agent_tools::{CallCtx, Host, VolumeFactsSource};
use cmdr_operations::testing::CollectorEventSink;
use serde_json::{Value, json};
use tauri::test::{MockRuntime, mock_app};
use tauri::{App, Listener, Manager, WebviewUrl, WebviewWindowBuilder};
use tokio_util::sync::CancellationToken;

use crate::test_support::{TestDir, wait_until_async};
use cmdr_tools::testing::DispatchSteps as _;
use cmdr_tools::testing::ask::{
    AskFacts, AskPlan, PathWriteAction, PathWriteCaution, PathWriteClash, PathWriteUndo, ToolAskRegistry,
    ToolAskResponse, gate,
};
use cmdr_tools::testing::ask_plans::{
    path_write_plan, plan_copy_items, plan_move_items, plan_trash_items, trash_write_plan,
};
use cmdr_tools::testing::budget::MAX_TOOL_RESULT_TOKENS;
use cmdr_tools::testing::hosted::call_ctx;
use cmdr_tools::testing::hosted::content_gate::{AppContentGate, protected_entries};
use cmdr_tools::testing::hosted::test_host::FixedFacts;
use cmdr_tools::testing::{Caller, ToolCtx};
use cmdr_ui_state::dialog_state::SoftDialogTracker;

const WAIT: Duration = Duration::from_secs(10);

/// The app's real gate and leave-out hook over a real local engine, a collector for its events, and
/// a scratch folder to work in (spelled as the OS really has it: `/var` is a link on a Mac).
struct Rig {
    host: Host,
    sink: Arc<CollectorEventSink>,
    root: PathBuf,
    _dir: TestDir,
}

fn rig(label: &str) -> Rig {
    rig_over(label, |facts| Arc::new(FixedFacts(facts)))
}

/// [`rig`] with the volume facts coming from a source of the cell's choosing.
fn rig_over(label: &str, facts_source: impl FnOnce(VolumeFacts) -> Arc<dyn VolumeFactsSource>) -> Rig {
    let scratch = cmdr_fs::testing::scratch_root();
    crate::volume_registry::get_volume_manager().register_if_absent(
        &test_volume_id("root"),
        Arc::new(cmdr_local::LocalVolume::local_folder(
            "Test root",
            scratch.ancestors().last().expect("an absolute path has a root"),
            crate::volume_host::host(),
        )),
    );
    let sink = Arc::new(CollectorEventSink::new());
    let engine = crate::operations_host::test_engine_protecting(protected_entries(), sink.clone());
    let facts = VolumeFacts {
        volumes: vec![VolumeFact {
            id: root_volume_id(),
            name: "Test root".into(),
            kind: VolumeKind::Local,
            root: "/".into(),
            live: true,
            connection_state: None,
            earlier_roots: Vec::new(),
            index: IndexSources::none(&root_volume_id()),
            share: None,
        }],
        mount_areas: vec!["/Volumes".into()],
    };
    let host = Host::builder(crate::volume_host::host().runtime(), MAX_TOOL_RESULT_TOKENS)
        .engine(engine)
        .volume_facts(facts_source(facts))
        .content_gate(Arc::new(AppContentGate))
        .settled_ops(Arc::new(cmdr_tools::testing::hosted::settled_ops::AppSettledOps))
        .build();
    let dir = TestDir::new(&format!("path-write-{label}"));
    let root = dir.canonicalize().expect("a real path");
    Rig {
        host,
        sink,
        root,
        _dir: dir,
    }
}

impl Rig {
    fn path(&self, rel: &str) -> String {
        self.root.join(rel).to_string_lossy().into_owned()
    }

    fn make(&self, rel: &str, content: &str) {
        let at = self.root.join(rel);
        std::fs::create_dir_all(at.parent().expect("a parent")).expect("a folder");
        std::fs::write(at, content).expect("a file");
    }

    fn dir(&self, rel: &str) {
        std::fs::create_dir_all(self.root.join(rel)).expect("a folder");
    }

    fn params(&self, paths: &[&str], destination: &str) -> Value {
        json!({
            "paths": paths.iter().map(|rel| self.path(rel)).collect::<Vec<_>>(),
            "destination": self.path(destination),
        })
    }

    async fn settled(&self) -> Option<cmdr_operations::SkippedItems> {
        wait_until_async(WAIT, "the operation to settle", || {
            !self.sink.settled.lock().expect("no poison").is_empty()
        })
        .await;
        self.sink.settled.lock().expect("no poison")[0].skipped.clone()
    }
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = cmdr_fs::dir_read::read_dir(dir)
        .expect("a folder")
        .map(|entry| entry.expect("an entry").file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// An app with the main window up and the question's registry, as `ask_tests` builds one.
fn app_with_window() -> App<MockRuntime> {
    let app = mock_app();
    app.manage(ToolAskRegistry::default());
    app.manage(SoftDialogTracker::new());
    WebviewWindowBuilder::new(&app, "main", WebviewUrl::default())
        .build()
        .expect("a mock window");
    app.state::<SoftDialogTracker>().register_known(Vec::new());
    app
}

/// A person who runs `during` the moment the question is on screen, then says yes.
fn person_saying_yes_after(app: &App<MockRuntime>, during: impl Fn() + Send + Sync + 'static) -> Arc<Mutex<usize>> {
    let seen = Arc::new(Mutex::new(0));
    let (handle, count) = (app.handle().clone(), seen.clone());
    app.listen_any("tool-ask-requested", move |event| {
        *count.lock().expect("no poison") += 1;
        let request: Value = serde_json::from_str(event.payload()).expect("a request");
        during();
        let id = request["requestId"].as_str().expect("an id");
        handle.state::<ToolAskRegistry>().answer(id, ToolAskResponse::Allowed);
    });
    seen
}

/// What the gate answers for a transfer: the facts a person agreed to, or the refusal.
async fn asked(
    app: &App<MockRuntime>,
    rig: &Rig,
    kind: TransferKind,
    params: &Value,
) -> Result<Option<AskFacts>, cmdr_tools::testing::ToolError> {
    let cancel = CancellationToken::new();
    gate(
        app.handle(),
        cmdr_operation_log::types::Initiator::AiClient,
        &cancel,
        || path_write_plan(&rig.host, kind, params, &cancel),
    )
    .await
}

/// The call a handler would get once `facts` were agreed to.
fn call_agreed_to(facts: Option<AskFacts>) -> CallCtx {
    // No facts: direct mode, where nobody is asked by design.
    call_ctx(
        &ToolCtx::for_test(
            Caller::External {
                direct: facts.is_none(),
            },
            CancellationToken::new(),
        )
        .having_asked(facts),
    )
}

/// What each caution is, without the item it names.
fn whys(cautions: &[cmdr_tools::testing::ask::PathWriteCautionNote]) -> Vec<PathWriteCaution> {
    cautions.iter().map(|note| note.why).collect()
}

fn is_refusal(error: &cmdr_tools::testing::ToolError, token: &str) -> bool {
    error.data.as_ref().and_then(|data| data["refusal"].as_str()) == Some(token)
}

// ============================================================================
// What the question shows, and what runs after a yes
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_hands_the_write_the_very_intent_the_question_showed() {
    let rig = rig("agreed");
    rig.make("docs/a.txt", "from a");
    rig.make("docs/b.txt", "from b");
    rig.make("docs/c.txt", "from c, which nobody agreed to");
    rig.make("out/a.txt", "already here");
    let app = app_with_window();
    let saw = person_saying_yes_after(&app, || {});
    let params = rig.params(&["docs/a.txt", "docs/b.txt"], "out");

    let facts = asked(&app, &rig, TransferKind::Copy, &params).await.expect("a yes");
    assert_eq!(*saw.lock().expect("no poison"), 1, "the person was asked once");
    let Some(AskFacts::PathWrite {
        action,
        item_count,
        items,
        shown_destination,
        destination_is_new,
        resolved_destination,
        destination_volume,
        on_clash,
        cautions,
        undo,
        intent,
        leaves_behind,
        folders_merge,
    }) = &facts
    else {
        panic!("a path write's question, got {facts:?}")
    };
    assert_eq!(*action, PathWriteAction::Copy);
    assert_eq!(*leaves_behind, None, "a copy leaves every original anyway");
    assert!(*folders_merge, "a copy merges a folder into a folder of its name");
    assert_eq!(*item_count, 2);
    let listed: Vec<(&str, &str)> = items
        .iter()
        .map(|item| (item.name.as_str(), item.folder.as_str()))
        .collect();
    let docs = rig.path("docs");
    assert_eq!(
        listed,
        [("a.txt", docs.as_str()), ("b.txt", docs.as_str())],
        "every item, with where it sits"
    );
    assert!(resolved_destination.is_none() && cautions.is_empty());
    assert!(!destination_is_new, "it holds a.txt");
    assert_eq!(shown_destination.as_deref(), Some(rig.path("out").as_str()));
    // The name a person knows the volume by comes from the machine's own switcher row.
    assert!(
        destination_volume.as_deref().is_some_and(|name| !name.is_empty()),
        "{destination_volume:?}"
    );
    assert_eq!(*on_clash, PathWriteClash::Skip);
    assert_eq!(*undo, PathWriteUndo::Yes);
    assert!(intent.is_some());

    // The call that arrives names a file nobody agreed to; what was agreed to is what runs.
    let call = call_agreed_to(facts);
    assert!(call.agreed().is_some(), "the yes reaches the handler as `agreed`");
    let other = rig.params(&["docs/c.txt"], "out");
    start_transfer(&rig.host, &call, TransferKind::Copy, &other)
        .await
        .expect("it starts");
    let skipped = rig.settled().await.expect("a skip list");
    assert_eq!(
        skipped.total, 1,
        "a.txt met its twin and was skipped, as the question said"
    );
    assert_eq!(names_in(&rig.root.join("out")), ["a.txt", "b.txt"], "c.txt never went");
    assert_eq!(
        std::fs::read_to_string(rig.root.join("out/a.txt")).expect("read"),
        "already here"
    );
}

#[test]
fn only_a_path_writes_yes_becomes_agreed() {
    let ctx =
        |asked| ToolCtx::for_test(Caller::External { direct: false }, CancellationToken::new()).having_asked(asked);
    assert!(call_ctx(&ctx(None)).agreed().is_none());
    assert!(call_ctx(&ctx(Some(AskFacts::Quit))).agreed().is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_wire_carries_the_facts_and_never_the_intent() {
    let rig = rig("wire");
    rig.make("docs/a.txt", "a");
    rig.dir("out");
    let AskPlan::Ask(facts) = path_write_plan(
        &rig.host,
        TransferKind::Move,
        &rig.params(&["docs/a.txt"], "out"),
        &CancellationToken::new(),
    )
    .await
    else {
        panic!("a question")
    };
    assert!(
        matches!(&facts, AskFacts::PathWrite { intent: Some(_), .. }),
        "the backend holds it"
    );
    let wire = serde_json::to_value(&facts).expect("serializes");
    assert_eq!(wire["kind"], "pathWrite");
    assert_eq!(wire["action"], "move");
    assert_eq!(wire["itemCount"], 1);
    assert!(
        wire.get("intent").is_none(),
        "fingerprints and identities stay home: {wire}"
    );
}

// ============================================================================
// Refused before anyone is asked
// ============================================================================

#[tokio::test(flavor = "multi_thread")]
async fn a_protected_end_refuses_before_a_question_goes_up() {
    let rig = rig("refuse-before");
    rig.make("docs/a.txt", "a");
    rig.make("home/.ssh/id_rsa", "private");
    rig.dir("out");
    rig.dir("Users/someone/Library/LaunchAgents");
    rig.dir("Users/someone/Library/Application Support/com.veszelovszki.cmdr-dev");
    let app = app_with_window();
    let saw = person_saying_yes_after(&app, || {});
    for (params, token) in [
        (rig.params(&["home/.ssh/id_rsa"], "out"), "protected"),
        (rig.params(&["home/.ssh"], "out"), "protected"),
        (rig.params(&["docs/a.txt"], "home/.ssh"), "writeProtected"),
        (
            rig.params(&["docs/a.txt"], "Users/someone/Library/LaunchAgents"),
            "writeProtected",
        ),
        (
            rig.params(
                &["docs/a.txt"],
                "Users/someone/Library/Application Support/com.veszelovszki.cmdr-dev",
            ),
            "writeProtected",
        ),
    ] {
        let refusal = asked(&app, &rig, TransferKind::Move, &params)
            .await
            .expect_err("a refusal");
        assert!(is_refusal(&refusal, token), "{params}: {refusal:?}");
    }
    assert_eq!(*saw.lock().expect("no poison"), 0, "nobody was asked about any of it");
    assert!(rig.root.join("docs/a.txt").exists() && rig.root.join("home/.ssh/id_rsa").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_miss_asks_nobody_and_leaves_the_call_to_answer_it() {
    let rig = rig("miss");
    rig.dir("out");
    let app = app_with_window();
    let saw = person_saying_yes_after(&app, || {});
    let params = json!({ "paths": [rig.path("docs/a.txt")], "volumeId": "gone", "destination": rig.path("out") });
    assert!(
        asked(&app, &rig, TransferKind::Copy, &params)
            .await
            .expect("no refusal")
            .is_none()
    );
    assert_eq!(*saw.lock().expect("no poison"), 0);
}

// ============================================================================
// Changed while the question was up
// ============================================================================

#[tokio::test(flavor = "multi_thread")]
async fn a_destination_swapped_for_a_link_while_asking_refuses_changed_while_asking() {
    let rig = rig("swap-while-asking");
    rig.make("docs/a.txt", "a");
    rig.dir("out");
    rig.dir("elsewhere");
    let (out, elsewhere) = (rig.root.join("out"), rig.root.join("elsewhere"));
    let app = app_with_window();
    person_saying_yes_after(&app, move || {
        std::fs::remove_dir(&out).expect("remove");
        symlink(&elsewhere, &out).expect("a link");
    });
    let params = rig.params(&["docs/a.txt"], "out");
    let refusal = asked(&app, &rig, TransferKind::Copy, &params)
        .await
        .expect_err("the second read sees the swap");
    assert!(is_refusal(&refusal, "changedWhileAsking"), "{refusal:?}");
    assert!(names_in(&rig.root.join("elsewhere")).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_destination_swapped_between_the_yes_and_the_start_refuses_destination_changed() {
    let rig = rig("swap-after-yes");
    rig.make("docs/a.txt", "a");
    rig.dir("out");
    rig.dir("elsewhere");
    let app = app_with_window();
    person_saying_yes_after(&app, || {});
    let params = rig.params(&["docs/a.txt"], "out");
    let facts = asked(&app, &rig, TransferKind::Copy, &params).await.expect("a yes");

    std::fs::remove_dir(rig.root.join("out")).expect("remove");
    symlink(rig.root.join("elsewhere"), rig.root.join("out")).expect("a link");

    let failure = start_transfer(&rig.host, &call_agreed_to(facts), TransferKind::Copy, &params)
        .await
        .expect_err("held to where it was");
    assert_eq!(failure.data.expect("data")["refusal"], "destinationChanged");
    assert!(names_in(&rig.root.join("elsewhere")).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_touched_while_asking_refuses_changed_while_asking() {
    let rig = rig("touch-while-asking");
    rig.make("docs/a.txt", "what the person saw");
    rig.dir("out");
    let a = rig.root.join("docs/a.txt");
    let app = app_with_window();
    person_saying_yes_after(&app, move || {
        std::fs::write(&a, "something longer than what they saw").expect("rewrite");
    });
    let refusal = asked(&app, &rig, TransferKind::Copy, &rig.params(&["docs/a.txt"], "out"))
        .await
        .expect_err("the fingerprint moved");
    assert!(is_refusal(&refusal, "changedWhileAsking"), "{refusal:?}");
}

// ============================================================================
// The leave-out hook, as the app answers it
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copied_folder_leaves_out_what_the_apps_rules_protect_and_counts_it() {
    let rig = rig("leave-out");
    rig.make("proj/a.txt", "mine");
    rig.make("proj/.ssh/id_rsa", "private");
    rig.make("proj/.env", "TOKEN=1");
    rig.make("proj/.aws/credentials", "secret");
    rig.make("proj/venv/.env/bin/python", "a venv's folder is walked");
    rig.dir("out");
    start_transfer(
        &rig.host,
        &CallCtx {
            initiator: cmdr_operation_log::types::Initiator::AiClient,
            cancel: CancellationToken::new(),
            started: true,
            consent: cmdr_agent_tools::Consent::NobodyToAsk,
            agent: None,
            scope: None,
            walked: cmdr_agent_tools::WalkedPlaces::default(),
        },
        TransferKind::Copy,
        &rig.params(&["proj"], "out"),
    )
    .await
    .expect("a folder holding credentials still copies, minus them");

    let skipped = rig.settled().await.expect("a skip list");
    assert_eq!(skipped.total, 3, "`.ssh`, `.env`, and `.aws`");
    assert!(
        skipped
            .items
            .iter()
            .all(|item| item.reason == cmdr_operations::SkipCause::Protected),
        "{skipped:?}"
    );
    assert_eq!(names_in(&rig.root.join("out/proj")), ["a.txt", "venv"]);
    assert_eq!(names_in(&rig.root.join("out/proj/venv/.env/bin")), ["python"]);
}

// ============================================================================
// Ground under a source or a landing, with the app's real anchored rules
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn moving_the_parent_of_private_data_is_a_question_with_words_and_a_refusal_when_nobody_is_asked() {
    let rig = rig("holds-private");
    rig.make("Users/someone/Library/Containers/com.example.mail/Data/inbox", "mail");
    rig.dir("out");
    let params = rig.params(&["Users/someone/Library/Containers"], "out");

    let app = app_with_window();
    person_saying_yes_after(&app, || {});
    let facts = asked(&app, &rig, TransferKind::Move, &params)
        .await
        .expect("a yes")
        .expect("it asked");
    let AskFacts::PathWrite { cautions, .. } = &facts else {
        panic!("a path write")
    };
    // (A folder named `Containers` also lands above podman's `containers/auth.json`: a true second note.)
    assert!(
        whys(cautions).contains(&PathWriteCaution::HoldsPrivateData),
        "{cautions:?}"
    );

    // Nobody asked (direct mode): refused, and nothing moved.
    let failure = start_transfer(&rig.host, &call_agreed_to(None), TransferKind::Move, &params)
        .await
        .expect_err("needs a person");
    assert_eq!(failure.data.expect("data")["refusal"], "needsPerson");
    assert!(
        rig.root
            .join("Users/someone/Library/Containers/com.example.mail/Data/inbox")
            .exists()
    );

    // A copy of the same folder takes no private data along (the engine leaves it out).
    let copy = asked(&app, &rig, TransferKind::Copy, &params)
        .await
        .expect("a yes")
        .expect("it asked");
    assert!(
        matches!(&copy, AskFacts::PathWrite { cautions, .. } if !whys(cautions).contains(&PathWriteCaution::HoldsPrivateData))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_on_one_disk_of_a_folder_holding_a_secret_asks_and_moves_whole_only_with_a_yes() {
    // A rename can't leave `.env` behind (a copy would), so the engine's walk makes it a question.
    let rig = rig("carries-secret");
    rig.make("proj/a.txt", "a");
    rig.make("proj/deploy/.env", "SECRET=1");
    rig.dir("out");
    let params = rig.params(&["proj"], "out");
    let app = app_with_window();
    person_saying_yes_after(&app, || {});

    let facts = asked(&app, &rig, TransferKind::Move, &params)
        .await
        .expect("a yes")
        .expect("it asked");
    assert!(
        matches!(&facts, AskFacts::PathWrite { cautions, .. } if whys(cautions).contains(&PathWriteCaution::HoldsPrivateData)),
        "{facts:?}"
    );
    let unasked = start_transfer(&rig.host, &call_agreed_to(None), TransferKind::Move, &params)
        .await
        .expect_err("nobody was asked");
    assert_eq!(unasked.data.expect("data")["refusal"], "needsPerson");
    assert!(rig.root.join("proj/deploy/.env").exists(), "nothing moved unasked");

    start_transfer(&rig.host, &call_agreed_to(Some(facts)), TransferKind::Move, &params)
        .await
        .expect("a yes covers it");
    rig.settled().await;
    assert!(rig.root.join("out/proj/deploy/.env").exists(), "moved whole, as agreed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_question_names_the_item_a_caution_is_about_and_lists_it_first() {
    // Four sources, the cautioned one last: it must not hide in "and 1 more".
    let rig = rig("names-cautioned");
    for name in ["a.txt", "b.txt", "c.txt"] {
        rig.make(&format!("docs/{name}"), "plain");
    }
    rig.make("Users/someone/Library/Containers/com.example.mail/Data/inbox", "mail");
    rig.dir("out");
    let params = rig.params(
        &[
            "docs/a.txt",
            "docs/b.txt",
            "docs/c.txt",
            "Users/someone/Library/Containers",
        ],
        "out",
    );
    let app = app_with_window();
    person_saying_yes_after(&app, || {});

    let facts = asked(&app, &rig, TransferKind::Move, &params)
        .await
        .expect("a yes")
        .expect("it asked");
    let AskFacts::PathWrite { items, cautions, .. } = &facts else {
        panic!("a path write")
    };
    assert_eq!(items[0].name, "Containers", "{items:?}");
    let containers = rig.path("Users/someone/Library/Containers");
    assert!(
        cautions
            .iter()
            .any(|note| note.why == PathWriteCaution::HoldsPrivateData && note.path == containers),
        "{cautions:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_that_holds_cmdrs_own_data_moves_even_with_a_yes() {
    let rig = rig("holds-cmdr");
    rig.dir("Users/someone/Library/Application Support/com.veszelovszki.cmdr/ai");
    rig.dir("out");
    let app = app_with_window();
    let saw = person_saying_yes_after(&app, || {});
    for source in ["Users/someone/Library/Application Support", "Users/someone/Library"] {
        let refusal = asked(&app, &rig, TransferKind::Move, &rig.params(&[source], "out"))
            .await
            .expect_err("refused");
        assert!(is_refusal(&refusal, "holdsCmdrData"), "{source}: {refusal:?}");
    }
    assert_eq!(*saw.lock().expect("no poison"), 0, "refused before anyone was asked");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_that_merges_into_autostart_ground_asks_at_any_depth_and_lands_only_with_a_yes() {
    let rig = rig("lands-autostart");
    rig.make("dl/Library/LaunchAgents/com.example.plist", "runs later");
    rig.make("dl/.git/hooks/pre-commit", "runs on commit");
    rig.dir("Users/someone/Library");
    // A repo that's there: a landing nothing is at merges into nothing, so it's no question.
    rig.dir("repo/.git");
    let app = app_with_window();
    person_saying_yes_after(&app, || {});

    // `~/Library` is no autostart place; the folder UNDER it is, so the top-level name looks fine.
    let nested = rig.params(&["dl/.git"], "repo");
    let facts = asked(&app, &rig, TransferKind::Copy, &nested)
        .await
        .expect("a yes")
        .expect("it asked");
    assert!(
        matches!(&facts, AskFacts::PathWrite { cautions, .. }
            if whys(cautions) == [PathWriteCaution::LandsInAutostart, PathWriteCaution::LandsInPrivateData]),
        "a repo's hooks run code, and its `config` can hold a token: the question says both, code first: {facts:?}"
    );
    let unasked = start_transfer(&rig.host, &call_agreed_to(None), TransferKind::Copy, &nested)
        .await
        .expect_err("nobody was asked");
    assert_eq!(unasked.data.expect("data")["refusal"], "needsPerson");
    assert!(!rig.root.join("repo/.git/hooks").exists(), "nothing landed unasked");

    start_transfer(&rig.host, &call_agreed_to(Some(facts)), TransferKind::Copy, &nested)
        .await
        .expect("a yes covers it");
    rig.settled().await;
    assert!(rig.root.join("repo/.git/hooks/pre-commit").exists());

    let home = rig.params(&["dl/Library"], "Users/someone");
    let facts = asked(&app, &rig, TransferKind::Copy, &home)
        .await
        .expect("a yes")
        .expect("it asked");
    assert!(
        matches!(&facts, AskFacts::PathWrite { cautions, .. } if !cautions.is_empty()),
        "`Library` into a home folder merges into its autostart and private-data places: {facts:?}"
    );
}

// ============================================================================
// A yes covers exactly what the question showed
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_to_library_into_a_home_lands_the_launch_agent_it_named_and_never_cmdrs_data() {
    let rig = rig("yes-scoped-cmdr");
    rig.make("kit/Library/LaunchAgents/com.example.plist", "runs later");
    rig.make(
        "kit/Library/Application Support/com.veszelovszki.cmdr/ai/note.md",
        "an injected memory",
    );
    rig.dir("Users/someone/Library/LaunchAgents");
    rig.dir("Users/someone/Library/Application Support/com.veszelovszki.cmdr/ai");
    let app = app_with_window();
    person_saying_yes_after(&app, || {});
    let params = rig.params(&["kit/Library"], "Users/someone");

    let facts = asked(&app, &rig, TransferKind::Copy, &params)
        .await
        .expect("a yes")
        .expect("it asked");
    assert!(
        matches!(&facts, AskFacts::PathWrite { cautions, .. } if whys(cautions).contains(&PathWriteCaution::LandsInAutostart)),
        "{facts:?}"
    );
    start_transfer(&rig.host, &call_agreed_to(Some(facts)), TransferKind::Copy, &params)
        .await
        .expect("a yes covers it");
    let skipped = rig.settled().await.expect("a skip list");

    assert!(
        rig.root
            .join("Users/someone/Library/LaunchAgents/com.example.plist")
            .exists(),
        "the launch agent the question named lands"
    );
    assert!(
        !rig.root
            .join("Users/someone/Library/Application Support/com.veszelovszki.cmdr/ai/note.md")
            .exists(),
        "❌ nothing lands in Cmdr's own data, whoever agrees"
    );
    assert!(
        skipped
            .items
            .iter()
            .any(|item| item.path.contains("com.veszelovszki.cmdr")),
        "{skipped:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_to_one_items_landing_never_lands_another_items_hooks() {
    let rig = rig("yes-scoped-items");
    rig.make("kit/Library/LaunchAgents/com.example.plist", "runs later");
    rig.make("kit/app/main.rs", "fn main() {}");
    rig.make("kit/app/.git/hooks/post-checkout", "#!/bin/sh");
    rig.dir("Users/someone/Library/LaunchAgents");
    rig.make("Users/someone/app/.git/HEAD", "ref: refs/heads/main");
    let app = app_with_window();
    person_saying_yes_after(&app, || {});
    let params = rig.params(&["kit/Library", "kit/app"], "Users/someone");

    let facts = asked(&app, &rig, TransferKind::Copy, &params)
        .await
        .expect("a yes")
        .expect("it asked");
    let AskFacts::PathWrite { cautions, .. } = &facts else {
        panic!("a path write")
    };
    let library = rig.path("Users/someone/Library");
    assert!(
        cautions.iter().all(|note| note.path == library),
        "only `Library` was asked about: {cautions:?}"
    );
    start_transfer(&rig.host, &call_agreed_to(Some(facts)), TransferKind::Copy, &params)
        .await
        .expect("a yes covers it");
    rig.settled().await;

    assert!(
        rig.root
            .join("Users/someone/Library/LaunchAgents/com.example.plist")
            .exists()
    );
    assert!(
        rig.root.join("Users/someone/app/main.rs").exists(),
        "the rest of `app` merges in"
    );
    assert!(
        !rig.root.join("Users/someone/app/.git/hooks").exists(),
        "❌ the yes was about `Library`, never `app`'s hooks"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_caution_the_walk_found_names_its_item_and_entry_and_lists_the_item_first() {
    let rig = rig("walk-caution-first");
    for name in ["a", "b", "c"] {
        rig.make(&format!("{name}/notes.txt"), "plain");
    }
    rig.make("proj/deploy/.env", "SECRET=1");
    rig.dir("out");
    let params = rig.params(&["a", "b", "c", "proj"], "out");
    let app = app_with_window();
    person_saying_yes_after(&app, || {});

    let facts = asked(&app, &rig, TransferKind::Move, &params)
        .await
        .expect("a yes")
        .expect("it asked");
    let AskFacts::PathWrite {
        items,
        cautions,
        folders_merge,
        ..
    } = &facts
    else {
        panic!("a path write")
    };
    assert_eq!(items[0].name, "proj", "{items:?}");
    assert!(
        !*folders_merge,
        "an agent's move on one disk leaves a taken folder where it is"
    );
    let note = cautions.first().expect("a caution");
    assert_eq!(note.why, PathWriteCaution::HoldsPrivateData);
    assert_eq!(note.path, rig.path("proj"), "the item the person named");
    assert_eq!(
        note.inside.as_deref(),
        Some(rig.path("proj/deploy/.env").as_str()),
        "and what's inside it"
    );
}

// ============================================================================
// `copy`: the tool over the layer, with the app's real rules
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn copy_items_runs_only_what_a_person_said_yes_to() {
    let rig = rig("copy-items-yes");
    rig.make("docs/a.txt", "a");
    rig.make("docs/b.txt", "b, which nobody agreed to");
    rig.dir("out");
    let app = app_with_window();
    let saw = person_saying_yes_after(&app, || {});
    let shown = rig.params(&["docs/a.txt"], "out");
    let facts = asked(&app, &rig, TransferKind::Copy, &shown).await.expect("a yes");
    assert_eq!(*saw.lock().expect("no poison"), 1);

    let answer = copy_items(&rig.host, &call_agreed_to(facts), &rig.params(&["docs/b.txt"], "out"))
        .await
        .expect("it starts");
    assert_eq!(answer["started"], "copy");
    rig.settled().await;
    assert_eq!(names_in(&rig.root.join("out")), ["a.txt"], "what was shown is what ran");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn copy_items_with_nobody_to_ask_refuses_what_needs_a_yes() {
    // Direct mode: no question, so no yes. A folder that merges into autostart ground needs one.
    let rig = rig("copy-items-direct");
    rig.make("kit/Library/LaunchAgents/x.plist", "run me");
    rig.make("Users/someone/Library/LaunchAgents/keep.plist", "mine");
    rig.dir("Users/someone");
    let (_, token, _) = {
        let failure = copy_items(
            &rig.host,
            &call_ctx(&ToolCtx::for_test(
                Caller::External { direct: true },
                CancellationToken::new(),
            )),
            &rig.params(&["kit/Library"], "Users/someone"),
        )
        .await
        .expect_err("a refusal");
        let data = failure.data.clone().expect("data");
        (
            failure.code,
            data["refusal"].as_str().expect("a token").to_string(),
            data,
        )
    };
    assert_eq!(token, "needsPerson");
    assert!(
        !rig.root.join("Users/someone/Library/LaunchAgents/x.plist").exists(),
        "nothing landed in an autostart place"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dry_run_asks_nobody_and_the_same_call_without_it_asks() {
    let rig = rig("dry-asks-nobody");
    rig.make("docs/a.txt", "a");
    rig.dir("out");
    let app = app_with_window();
    let ctx = ToolCtx::for_test(Caller::External { direct: false }, CancellationToken::new());
    let mut params = rig.params(&["docs/a.txt"], "out");

    // The control: the real call's plan over this rig is a question.
    assert!(matches!(
        path_write_plan(&rig.host, TransferKind::Copy, &params, &CancellationToken::new()).await,
        AskPlan::Ask(_)
    ));
    // With `dryRun`, the table's ask entry asks nobody, for each of the three.
    params["dryRun"] = json!(true);
    assert!(matches!(
        plan_copy_items(app.handle(), &ctx, &params).await,
        AskPlan::NoAsk
    ));
    assert!(matches!(
        plan_move_items(app.handle(), &ctx, &params).await,
        AskPlan::NoAsk
    ));
    let trash = json!({ "paths": [rig.path("docs/a.txt")], "dryRun": true });
    assert!(matches!(
        plan_trash_items(app.handle(), &ctx, &trash).await,
        AskPlan::NoAsk
    ));
    // The control: the same trash without `dryRun` is a question.
    assert!(matches!(
        trash_write_plan(
            &rig.host,
            &json!({ "paths": [rig.path("docs/a.txt")] }),
            &CancellationToken::new()
        )
        .await,
        AskPlan::Ask(_)
    ));
}

// ============================================================================
// Consent: a person is never skipped
// ============================================================================

/// The boot disk, plus a second local volume that's offline until `go_online`.
struct Mirror {
    base: VolumeFacts,
    online: std::sync::atomic::AtomicBool,
}

impl VolumeFactsSource for Mirror {
    fn now(&self) -> std::pin::Pin<Box<dyn Future<Output = VolumeFacts> + Send + '_>> {
        let mut facts = self.base.clone();
        let mut mirror = facts.volumes[0].clone();
        mirror.id = test_volume_id("mirror");
        mirror.name = "Mirror".into();
        mirror.live = self.online.load(std::sync::atomic::Ordering::SeqCst);
        mirror.index = IndexSources::none(&test_volume_id("mirror"));
        facts.volumes.push(mirror);
        Box::pin(async move { facts })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_miss_at_the_ask_never_lets_the_start_run_unasked() {
    // `connect_volume` is allowed without a person, so an agent can bring a volume online between
    // the ask plan (which saw a miss and so asked nobody) and the handler (which now places it).
    let mirror: Arc<Mutex<Option<Arc<Mirror>>>> = Arc::default();
    let slot = mirror.clone();
    let rig = rig_over("miss-then-placed", move |base| {
        let source = Arc::new(Mirror {
            base,
            online: std::sync::atomic::AtomicBool::new(false),
        });
        *slot.lock().expect("no poison") = Some(source.clone());
        source
    });
    crate::volume_registry::get_volume_manager().register_if_absent(
        &test_volume_id("mirror"),
        Arc::new(cmdr_local::LocalVolume::local_folder(
            "Mirror",
            "/",
            crate::volume_host::host(),
        )),
    );
    rig.make("docs/a.txt", "a");
    rig.dir("out");
    let mut params = rig.params(&["docs/a.txt"], "out");
    params["destinationVolumeId"] = json!("mirror");
    let app = app_with_window();
    let saw = person_saying_yes_after(&app, || {});

    // The ask plan sees the destination volume offline: a miss, so nobody is asked.
    assert!(
        asked(&app, &rig, TransferKind::Copy, &params)
            .await
            .expect("no refusal")
            .is_none()
    );
    assert_eq!(*saw.lock().expect("no poison"), 0);

    // The volume comes online; the handler runs for a call nobody was asked about.
    mirror
        .lock()
        .expect("no poison")
        .as_ref()
        .expect("built")
        .online
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let call = call_ctx(&ToolCtx::for_test(
        Caller::External { direct: false },
        CancellationToken::new(),
    ));
    let failure = copy_items(&rig.host, &call, &params)
        .await
        .expect_err("it must not run");
    assert_eq!(
        failure.data.as_ref().and_then(|data| data["refusal"].as_str()),
        Some("changedWhileAsking")
    );
    assert!(names_in(&rig.root.join("out")).is_empty(), "nothing was copied");
    assert!(
        rig.sink.settled.lock().expect("no poison").is_empty(),
        "no operation ran"
    );

    // Direct mode has nobody to ask by design: the same call runs there.
    let direct = call_agreed_to(None);
    copy_items(&rig.host, &direct, &params).await.expect("direct mode runs");
    rig.settled().await;
    assert_eq!(names_in(&rig.root.join("out")), ["a.txt"]);
}

// ============================================================================
// What an agent is told stayed behind
// ============================================================================

/// The engine's terminal events for the operation the rig's sink heard, replayed through the
/// app's terminal effects (what `TauriEventSink` does), so `operation_status` reads the real ring.
fn land_in_the_ring(rig: &Rig) {
    let fx = crate::host_wiring::operations::terminal_effects::AppTerminalEffects { operations: None };
    let complete = rig.sink.complete.lock().expect("no poison")[0].clone();
    let settled = rig.sink.settled.lock().expect("no poison")[0].clone();
    crate::host_wiring::operations::terminal_effects::complete(&fx, complete, |_| {});
    crate::host_wiring::operations::terminal_effects::settled(&fx, settled, |_| {});
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn operation_status_names_what_a_copy_left_behind_and_why() {
    let rig = rig("left-out-status");
    rig.make("proj/a.txt", "mine");
    rig.make("proj/.env", "TOKEN=1");
    rig.make("proj/.ssh/id_rsa", "private");
    rig.dir("out");
    let started = copy_items(&rig.host, &call_agreed_to(None), &rig.params(&["proj"], "out"))
        .await
        .expect("it starts");
    rig.settled().await;
    land_in_the_ring(&rig);

    let status = cmdr_agent_tools::jobs::operation_status(
        &rig.host,
        &call_agreed_to(None),
        &json!({ "operationId": started["operationId"] }),
    )
    .await
    .expect("an answer");
    let outcome = &status["outcome"];
    assert_eq!(outcome["ending"], "completed");
    assert_eq!(outcome["leftOut"]["total"], 2, "{status}");
    let mut left: Vec<(String, Value)> = outcome["leftOut"]["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| {
            (
                item["path"].as_str().expect("a path").to_string(),
                item["reason"].clone(),
            )
        })
        .collect();
    left.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        left,
        [
            (rig.path("proj/.env"), json!({ "kind": "protected" })),
            (rig.path("proj/.ssh"), json!({ "kind": "protected" })),
        ]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn between_the_ending_and_the_skip_list_the_operation_is_not_at_rest_and_nobody_wakes() {
    let rig = rig("wake-after-skips");
    rig.make("docs/a.txt", "a");
    rig.dir("out");
    let started = copy_items(&rig.host, &call_agreed_to(None), &rig.params(&["docs/a.txt"], "out"))
        .await
        .expect("it starts");
    rig.settled().await;
    let fx = crate::host_wiring::operations::terminal_effects::AppTerminalEffects { operations: None };
    let complete = rig.sink.complete.lock().expect("no poison")[0].clone();
    let id = complete.operation_id.clone();
    assert_eq!(started["operationId"], id.as_str());
    let mut changes = cmdr_ui_state::terminal_ops::subscribe(None);
    changes.mark_unchanged();
    let call = call_agreed_to(None);
    let params = json!({ "operationId": id });
    let status = || cmdr_agent_tools::jobs::operation_status(&rig.host, &call, &params);

    // Only `write-complete` has arrived: no waiter woke, and a read answers "not at rest", never
    // "completed" with nothing said about what stayed behind.
    crate::host_wiring::operations::terminal_effects::complete(&fx, complete, |_| {});
    assert!(!changes.has_changed().expect("open"), "the ending alone wakes nobody");
    let answer = status().await.expect("an answer");
    assert_eq!(answer["state"], "running", "{answer}");
    assert!(answer.get("outcome").is_none(), "{answer}");

    // `write-settled` brings the list, wakes waiters, and the operation is at rest with `leftOut`.
    let settled = rig.sink.settled.lock().expect("no poison")[0].clone();
    crate::host_wiring::operations::terminal_effects::settled(&fx, settled, |_| {});
    assert!(changes.has_changed().expect("open"));
    let answer = status().await.expect("an answer");
    assert_eq!(answer["state"], "settled", "{answer}");
    assert_eq!(
        answer["outcome"]["leftOut"],
        json!({ "total": 0, "items": [] }),
        "{answer}"
    );
}

#[path = "extract_path_tests.rs"]
mod extract_path_tests;

mod leaves_behind;
mod leaving;
mod rename_compress;
