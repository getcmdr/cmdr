//! The human gate over `operations_rollback`, end to end with the app's real rules: the question a
//! person is asked, a refusal that comes before any question, a no that changes nothing, and a yes
//! that reaches the handler as the one operation it named. Real folders, the app's real gate and
//! engine hook over a real journal, a fake person listening on the event the dialog listens on.
#![cfg(unix)]

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmdr_agent_tools::place::{IndexSources, VolumeFact, VolumeFacts, VolumeKind};
use cmdr_agent_tools::write::copy_items;
use cmdr_agent_tools::{Consent, Host};
use cmdr_operation_log::store::{open_read_connection, read_operation};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OpKind, RollbackState};
use cmdr_operations::testing::{CollectorEventSink, TestOperationLog};
use serde_json::{Value, json};
use tauri::test::{MockRuntime, mock_app};
use tauri::{App, Listener, Manager, WebviewUrl, WebviewWindowBuilder};
use tokio_util::sync::CancellationToken;

use super::ask::{AskFacts, AskPlan, ToolAskRegistry, ToolAskResponse, gate};
use super::ask_plans::rollback_plan;
use super::hosted::call_ctx;
use super::hosted::content_gate::{AppContentGate, protected_entries};
use super::hosted::test_host::FixedFacts;
use super::{Caller, ToolCtx};
use crate::agent::chat::budget::MAX_TOOL_RESULT_TOKENS;
use crate::test_support::{TestDir, wait_until_async};
use crate::ui_state::dialog_state::SoftDialogTracker;

const WAIT: Duration = Duration::from_secs(10);

/// The app's real gate over a real local engine that journals, and a scratch folder to work in.
struct Rig {
    host: Host,
    log: TestOperationLog,
    root: PathBuf,
    _dir: TestDir,
}

fn rig(label: &str) -> Rig {
    let scratch = cmdr_fs::testing::scratch_root();
    crate::file_system::volume::manager::get_volume_manager().register_if_absent(
        &cmdr_fs::testing::test_volume_id("root"),
        Arc::new(cmdr_local::LocalVolume::local_folder(
            "Test root",
            scratch.ancestors().last().expect("an absolute path has a root"),
            crate::volume_host::host(),
        )),
    );
    let log = TestOperationLog::opened(&format!("rollback-ask-{label}"));
    let sink = Arc::new(CollectorEventSink::new());
    let engine = crate::operations_host::test_engine_journaling_protecting(&log, protected_entries(), sink);
    let facts = VolumeFacts {
        volumes: vec![VolumeFact {
            id: "root".into(),
            name: "Test root".into(),
            kind: VolumeKind::Local,
            root: "/".into(),
            live: true,
            connection_state: None,
            earlier_roots: Vec::new(),
            index: IndexSources::none("root"),
            share: None,
        }],
        mount_areas: vec!["/Volumes".into()],
    };
    let host = Host::builder(crate::volume_host::host().runtime(), MAX_TOOL_RESULT_TOKENS)
        .engine(engine)
        .volume_facts(Arc::new(FixedFacts(facts)))
        .content_gate(Arc::new(AppContentGate))
        .settled_ops(Arc::new(super::hosted::settled_ops::AppSettledOps))
        .build();
    let dir = TestDir::new(&format!("rollback-ask-{label}"));
    let root = dir.canonicalize().expect("a real path");
    Rig {
        host,
        log,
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

    /// A copy of `docs/a.txt` into `out`, started by `caller`, over and journaled. Answers its id.
    async fn copied(&self, caller: Caller) -> String {
        self.make("docs/a.txt", "from a");
        std::fs::create_dir_all(self.root.join("out")).expect("a folder");
        let params = json!({ "paths": [self.path("docs/a.txt")], "destination": self.path("out") });
        let ctx = ToolCtx {
            caller,
            cancel: CancellationToken::new(),
            conversation_id: None,
            asked: None,
            agent: None,
        };
        let answer = copy_items(&self.host, &call_ctx(&ctx), &params)
            .await
            .expect("it starts");
        let id = answer["operationId"].as_str().expect("an id").to_string();
        let db = self.log.db().to_path_buf();
        wait_until_async(WAIT, "the journal row to settle", || {
            open_read_connection(&db)
                .ok()
                .and_then(|conn| read_operation(&conn, &id).ok().flatten())
                .is_some_and(|row| row.execution_status == ExecutionStatus::Done)
        })
        .await;
        // The row reads done a moment before the engine lets the operation go, and a rollback asks
        // the engine first: until then it's refused as still running, with nobody asked.
        let engine = self.host.engine().expect("the rig has an engine");
        wait_until_async(WAIT, "the operation to leave the queue", || {
            !engine.list_operations().iter().any(|op| op.operation_id == id)
        })
        .await;
        self.log.writer().flush_blocking().expect("the journal drains");
        id
    }

    fn state_of(&self, id: &str) -> RollbackState {
        let conn = open_read_connection(self.log.db()).expect("read connection");
        read_operation(&conn, id).expect("read").expect("a row").rollback_state
    }
}

/// An app with the main window up and the question's registry.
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

/// A person who answers every question with `answer`, and counts the questions.
fn person_answering(app: &App<MockRuntime>, answer: ToolAskResponse) -> Arc<Mutex<usize>> {
    let seen = Arc::new(Mutex::new(0));
    let (handle, count) = (app.handle().clone(), seen.clone());
    app.listen_any("tool-ask-requested", move |event| {
        *count.lock().expect("no poison") += 1;
        let request: Value = serde_json::from_str(event.payload()).expect("a request");
        let id = request["requestId"].as_str().expect("an id");
        handle.state::<ToolAskRegistry>().answer(id, answer.clone());
    });
    seen
}

/// What the gate answers for a rollback: the facts a person agreed to, or the refusal.
async fn asked(app: &App<MockRuntime>, rig: &Rig, params: &Value) -> Result<Option<AskFacts>, super::ToolError> {
    let cancel = CancellationToken::new();
    gate(app.handle(), Initiator::AiClient, &cancel, || {
        rollback_plan(&rig.host, params, &cancel)
    })
    .await
}

fn refusal_token(error: &super::ToolError) -> Option<&str> {
    error.data.as_ref().and_then(|data| data["refusal"].as_str())
}

fn rollback_params(id: &str) -> Value {
    json!({ "operationId": id })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_question_names_the_operation_and_who_started_it_and_a_yes_takes_it_back() {
    let rig = rig("yes");
    let id = rig.copied(Caller::External { direct: true }).await;
    let app = app_with_window();
    let saw = person_answering(&app, ToolAskResponse::Allowed);

    let facts = asked(&app, &rig, &rollback_params(&id)).await.expect("a yes");

    assert_eq!(*saw.lock().expect("no poison"), 1, "the person was asked once");
    let Some(AskFacts::Rollback {
        operation_id,
        op_kind,
        archive_subkind,
        started_by,
        item_count,
        items_done,
        execution_status,
        rest,
        cautions,
        agreed,
    }) = &facts
    else {
        panic!("a rollback's question, got {facts:?}")
    };
    assert_eq!(operation_id, &id);
    assert_eq!(*op_kind, OpKind::Copy);
    assert!(archive_subkind.is_none());
    assert_eq!(*started_by, Initiator::AiClient, "the question says who started it");
    assert_eq!((*item_count, *items_done, *rest), (1, 1, false));
    assert_eq!(*execution_status, ExecutionStatus::Done);
    assert!(cautions.is_empty() && agreed.is_empty());

    // The call that arrives after the yes carries it as THIS operation's, and runs.
    let call = call_ctx(&ToolCtx {
        caller: Caller::External { direct: false },
        cancel: CancellationToken::new(),
        conversation_id: None,
        asked: facts,
        agent: None,
    });
    assert!(matches!(&call.consent, Consent::AgreedRollback { operation_id, .. } if *operation_id == id));
    let answer = cmdr_agent_tools::jobs::operations_rollback(&rig.host, &call, &rollback_params(&id))
        .await
        .expect("it rolls back");
    assert_eq!(answer["outcome"], "rolledBack");
    assert!(!rig.root.join("out/a.txt").exists());
    assert_eq!(rig.state_of(&id), RollbackState::RolledBack);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_no_changes_nothing() {
    let rig = rig("no");
    let id = rig.copied(Caller::External { direct: true }).await;
    let app = app_with_window();
    let saw = person_answering(&app, ToolAskResponse::Declined);

    let error = asked(&app, &rig, &rollback_params(&id)).await.expect_err("a no");

    assert_eq!(*saw.lock().expect("no poison"), 1);
    assert_eq!(refusal_token(&error), Some("declined"));
    assert!(rig.root.join("out/a.txt").exists(), "the copy stays");
    assert_eq!(rig.state_of(&id), RollbackState::Rollbackable);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_can_not_run_is_refused_before_anyone_is_asked() {
    let rig = rig("refuse-first");
    let id = rig.copied(Caller::External { direct: true }).await;
    let app = app_with_window();
    let saw = person_answering(&app, ToolAskResponse::Allowed);

    let error = asked(&app, &rig, &rollback_params("no-such-operation"))
        .await
        .expect_err("unknown");
    assert_eq!(refusal_token(&error), Some("unknownOperation"));

    // Rolled back once already: the second ask is refused, typed, and raises nothing.
    let facts = asked(&app, &rig, &rollback_params(&id)).await.expect("a yes");
    let call = call_ctx(&ToolCtx {
        caller: Caller::External { direct: false },
        cancel: CancellationToken::new(),
        conversation_id: None,
        asked: facts,
        agent: None,
    });
    cmdr_agent_tools::jobs::operations_rollback(&rig.host, &call, &rollback_params(&id))
        .await
        .expect("it rolls back");
    let asked_before = *saw.lock().expect("no poison");
    let error = asked(&app, &rig, &rollback_params(&id)).await.expect_err("done");
    assert_eq!(refusal_token(&error), Some("alreadyRolledBack"));
    assert_eq!(*saw.lock().expect("no poison"), asked_before, "nobody was asked again");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dry_run_asks_nobody() {
    let rig = rig("dry");
    let id = rig.copied(Caller::External { direct: true }).await;
    let app = app_with_window();
    let saw = person_answering(&app, ToolAskResponse::Allowed);
    let ctx = ToolCtx {
        caller: Caller::External { direct: false },
        cancel: CancellationToken::new(),
        conversation_id: None,
        asked: None,
        agent: None,
    };
    let params = json!({ "operationId": id, "dryRun": true });

    // The table's plan for a dry run is `NoAsk`; the host answers the plan itself.
    assert!(matches!(
        super::ask_plans::plan_operations_rollback(app.handle(), &ctx, &params).await,
        AskPlan::NoAsk
    ));
    assert_eq!(*saw.lock().expect("no poison"), 0);
    let answer = cmdr_agent_tools::jobs::operations_rollback(&rig.host, &call_ctx(&ctx), &params)
        .await
        .expect("a plan");
    assert_eq!(answer["dryRun"], true);
    assert_eq!(
        answer["needsPerson"], true,
        "an unasked, non-direct call would need a person"
    );
    assert_eq!(rig.state_of(&id), RollbackState::Rollbackable);
}

#[test]
fn the_wire_carries_the_facts_a_dialog_words_and_nothing_to_run_from() {
    let facts = AskFacts::Rollback {
        operation_id: "op-1".into(),
        op_kind: OpKind::Copy,
        archive_subkind: None,
        started_by: Initiator::Agent,
        item_count: 3,
        items_done: 2,
        execution_status: ExecutionStatus::Canceled,
        rest: true,
        cautions: Vec::new(),
        agreed: Vec::new(),
    };
    assert_eq!(
        serde_json::to_value(&facts).expect("serializes"),
        json!({
            "kind": "rollback",
            "operationId": "op-1",
            "opKind": "copy",
            "archiveSubkind": null,
            "startedBy": "agent",
            "itemCount": 3,
            "itemsDone": 2,
            "executionStatus": "canceled",
            "rest": true,
            "cautions": [],
        })
    );
}

#[test]
fn only_a_rollbacks_yes_becomes_a_rollback_consent() {
    let ctx = |asked| ToolCtx {
        caller: Caller::External { direct: false },
        cancel: CancellationToken::new(),
        conversation_id: None,
        asked,
        agent: None,
    };
    assert!(matches!(call_ctx(&ctx(None)).consent, Consent::NotAsked));
    assert!(matches!(
        call_ctx(&ctx(Some(AskFacts::Quit))).consent,
        Consent::NotAsked
    ));
    let direct = ToolCtx {
        caller: Caller::External { direct: true },
        ..ctx(None)
    };
    assert!(matches!(call_ctx(&direct).consent, Consent::NobodyToAsk));
}
