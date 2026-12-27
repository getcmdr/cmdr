//! One whole turn over a synthetic home, through the shipped runtime, prompt, and declarations: `run_turn` for a request
//! somebody typed, `run_wake` for a folder that got busy on its own. What it staged, said, saved, and spent comes back
//! as one record a score reads.

use std::sync::Arc;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_main_db::proposals::{list_groups, page_ops};
use cmdr_main_db::types::{OpStatus, ProposalStatus, ProposalVerb, TurnOrigin};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::dispatcher::{CallLog, Called, HomeDispatcher};
use super::ground::Ground;
use super::tree::{Home, NOW};
use crate::chat::context::{ContextEnvelope, EnvelopeFreshness, EnvelopeVolume};
use crate::chat::effort::{EffortChoice, ModelReport};
use crate::chat::runtime::{TurnParams, TurnResult, UserTurn, run_turn};
use crate::chat::{budget, session};
use crate::llm::types::{AgentPart, AgentRole, ProviderTag};
use crate::llm::{AgentLlm, CallSettings};
use crate::store::{self, StoredContent};
use crate::wake::inbox::Inbox;
use crate::wake::interest::{DEFAULT_HOT_DELAY, FolderImportance};
use crate::wake::{ChangeCounters, EventBundle, WakeOutcome, WakeParams, WakeReadiness, run_wake};

/// The most ops one run's group is read with: far past what a home holds.
const EVERY_OP: u32 = 10_000;
/// The most messages one run's thread is read with.
const EVERY_MESSAGE: u32 = 10_000;

/// What starts the turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Start {
    /// Somebody asks for the cleanup in the rail.
    Asked,
    /// Files arrived in the folder, and the agent woke on its own.
    Woken,
}

/// The model a run talks to, sized as the app would size it.
#[derive(Debug, Clone)]
pub struct Slot {
    pub provider: ProviderTag,
    pub model: String,
    pub prompt_budget: usize,
    pub call: CallSettings,
}

impl Slot {
    /// A cloud model as a person who changed nothing gets it: Recommended effort, Automatic chat memory, sized by what
    /// the provider `reported` about it (`None` when its list never answered).
    ///
    /// # Panics
    ///
    /// On a local model, whose window is its server's to say.
    pub fn recommended(provider: ProviderTag, model: &str, reported: Option<&ModelReport>) -> Self {
        assert_ne!(provider, ProviderTag::Local, "a local model is sized by its server");
        let call = session::call_settings_from(provider, model, reported, 0, EffortChoice::Recommended);
        let sized = budget::resolve_prompt_budget(budget::BudgetInputs {
            provider,
            model,
            user_choice: None,
            local_context_tokens: 0,
            reported_window_tokens: reported.and_then(|it| it.context_window_tokens).map(|it| it as usize),
            reply_tokens: call.max_output_tokens as usize,
        });
        Self {
            provider,
            model: model.to_string(),
            prompt_budget: sized.expect("only a local window is refused").prompt_tokens,
            call,
        }
    }
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Ending {
    Answered,
    /// A wake that said there was nothing worth raising.
    Quiet,
    /// No answer, with the runtime's own word for why.
    Failed(String),
}

/// One staged op.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedOp {
    pub path: String,
    /// The name it lands under, when that's a new one.
    pub new_name: Option<String>,
}

/// One group waiting for the person when the turn ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedGroup {
    pub verb: ProposalVerb,
    pub title: String,
    pub rationale: Option<String>,
    /// The folder a move, copy, or extract lands in, a rename's parent, or a compress's archive.
    pub destination: Option<String>,
    pub ops: Vec<StagedOp>,
}

/// What a run spent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Spent {
    pub prompt_tokens: u64,
    /// Of `prompt_tokens`, what the provider's cache served.
    pub cache_read_tokens: u64,
    pub completion_tokens: u64,
    /// Micro-USD, by `pricing`.
    pub cost_micros: i64,
}

/// Everything a run left behind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub ending: Ending,
    /// The last thing it said; a quiet wake's reason.
    pub reply: String,
    pub staged: Vec<StagedGroup>,
    /// Every tool call, `use_tool` already unwrapped.
    pub calls: Vec<Called>,
    /// The notes as they stand after the turn.
    pub notes: Vec<String>,
    pub spent: Spent,
    pub wall_ms: u64,
}

/// Runs one turn over `home`. `llm_for` builds the model for the thread, as the app builds its own.
///
/// # Panics
///
/// When the ground can't be laid or its store can't be read.
pub async fn run(home: &Arc<Home>, start: Start, slot: &Slot, llm_for: &dyn Fn(i64) -> Box<dyn AgentLlm>) -> Record {
    let ground = Arc::new(Ground::lay(Arc::clone(home)).await);
    let conn = cmdr_main_db::open_write_connection(&ground.db_path()).expect("the store opens");
    let log = CallLog::default();
    let started = std::time::Instant::now();
    let (ending, said) = match start {
        Start::Asked => asked(&ground, &conn, slot, llm_for, &log).await,
        Start::Woken => woken(&ground, &conn, slot, llm_for, &log).await,
    };
    let calls = log.lock_ignore_poison().clone();
    let notes = ground.memory.read_for_prompt(usize::MAX);
    Record {
        ending,
        reply: said,
        staged: staged(&conn),
        calls,
        notes: notes.into_iter().map(|note| note.text).collect(),
        spent: spent(&conn),
        wall_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    }
}

async fn asked(
    ground: &Arc<Ground>,
    conn: &Connection,
    slot: &Slot,
    llm_for: &dyn Fn(i64) -> Box<dyn AgentLlm>,
    log: &CallLog,
) -> (Ending, String) {
    let description = &ground.home.description;
    let thread = store::create_conversation(conn, description.name, NOW, None).expect("a thread");
    let envelope = envelope(&ground.home, slot);
    let params = TurnParams {
        conversation_id: thread,
        origin: TurnOrigin::Text,
        user: Some(UserTurn::Text(description.request)),
        cmdr_md: Some(description.cmdr_md),
        memory: &[],
        envelope: &envelope,
        offset: jiff::tz::Offset::UTC,
        now_secs: NOW,
        provider: slot.provider,
        model: slot.model.clone(),
        prompt_budget: slot.prompt_budget,
        chat_memory_tokens: slot.prompt_budget,
        call: slot.call,
        // Nobody is there to say "keep going"; the runner's own budget is what stops a run of runs.
        spend_pause: None,
    };
    let dispatcher = HomeDispatcher::new(Arc::clone(ground), thread, Arc::clone(log));
    let (sink, _events) = tokio::sync::mpsc::unbounded_channel();
    let tools = cmdr_tools::agent_tool_declarations();
    let llm = llm_for(thread);
    let stop = CancellationToken::new();
    let result = run_turn(llm.as_ref(), &dispatcher, conn, &tools, &params, &sink, &stop).await;
    (ending_of(&result), last_words(conn, thread))
}

async fn woken(
    ground: &Arc<Ground>,
    conn: &Connection,
    slot: &Slot,
    llm_for: &dyn Fn(i64) -> Box<dyn AgentLlm>,
    log: &CallLog,
) -> (Ending, String) {
    let home = &ground.home;
    let envelope = envelope(home, slot);
    let mut inbox = Inbox::default();
    let now = NOW.unsigned_abs();
    inbox.admit(
        EventBundle {
            folder: home.scope(),
            counters: ChangeCounters {
                created: u32::try_from(home.children(&home.scope()).len()).unwrap_or(u32::MAX),
                ..ChangeCounters::default()
            },
            window_start: now,
            last_event_at: now,
        },
        FolderImportance::Scored(0.9),
        DEFAULT_HOT_DELAY,
        now,
    );
    let due = inbox.next_deadline().expect("a busy folder comes due");
    let tools = cmdr_tools::agent_tool_declarations();
    let params = WakeParams {
        readiness: WakeReadiness::Ready,
        now_secs: i64::try_from(due).unwrap_or(NOW),
        digest_budget_tokens: budget::wake_digest_budget(slot.prompt_budget),
        envelope: &envelope,
        tools: &tools,
        offset: jiff::tz::Offset::UTC,
        provider: slot.provider,
        model: slot.model.clone(),
        prompt_budget: slot.prompt_budget,
        chat_memory_tokens: slot.prompt_budget,
        call: slot.call,
        memory: &[],
        cmdr_md: Some(home.description.cmdr_md),
    };
    let dispatcher_for = |thread| -> Box<dyn crate::chat::runtime::ToolDispatcher> {
        Box::new(HomeDispatcher::new(Arc::clone(ground), thread, Arc::clone(log)))
    };
    let (sink, _events) = tokio::sync::mpsc::unbounded_channel();
    let stop = CancellationToken::new();
    let outcome = run_wake(llm_for, &dispatcher_for, conn, &mut inbox, params, &sink, &stop).await;
    match outcome {
        WakeOutcome::Ran {
            conversation_id,
            result,
            ..
        } => (ending_of(&result), last_words(conn, conversation_id)),
        WakeOutcome::Quiet { reason, .. } => (Ending::Quiet, reason.unwrap_or_default()),
        other => (Ending::Failed(format!("{other:?}")), String::new()),
    }
}

fn ending_of(result: &TurnResult) -> Ending {
    match result {
        TurnResult::Answered { .. } => Ending::Answered,
        TurnResult::Failed(kind) => Ending::Failed(format!("{kind:?}")),
        TurnResult::Cancelled => Ending::Failed("Cancelled".to_string()),
    }
}

/// The person has the folder open, on the one disk there is.
fn envelope(home: &Home, slot: &Slot) -> ContextEnvelope {
    ContextEnvelope {
        captured_at: NOW,
        focused_pane_path: Some(home.scope()),
        cursor_item: None,
        selection_count: 0,
        volumes: vec![EnvelopeVolume {
            name: "Test disk".to_string(),
            freshness: EnvelopeFreshness::Fresh,
            connectivity: None,
        }],
        attachments: Vec::new(),
        denied_names: Vec::new(),
        rename_batch_files: budget::files_per_batch(slot.prompt_budget),
    }
}

/// The text of the thread's last assistant message.
fn last_words(conn: &Connection, thread: i64) -> String {
    let detail = store::get_conversation(conn, thread, EVERY_MESSAGE, 0).expect("the store reads");
    let messages = detail.map(|detail| detail.messages).unwrap_or_default();
    let last = messages.into_iter().rev().find_map(|message| match message.content {
        StoredContent::Message {
            role: AgentRole::Assistant,
            parts,
        } => Some(parts),
        StoredContent::Message { .. } | StoredContent::Event(_) => None,
    });
    let texts = last.unwrap_or_default().into_iter().filter_map(|part| match part {
        AgentPart::Text(text) => Some(text),
        _ => None,
    });
    texts.collect::<Vec<_>>().join("\n")
}

/// What waits for the person: every pending group with its live ops, a server's card aside.
fn staged(conn: &Connection) -> Vec<StagedGroup> {
    let mut groups = list_groups(conn, Some(ProposalStatus::Pending)).expect("the store reads");
    groups.retain(|summary| summary.server.is_none());
    groups.sort_by_key(|summary| summary.group.id);
    let ops_of = |group_id| {
        let ops = page_ops(conn, group_id, EVERY_OP, 0).expect("the store reads");
        let live = ops.into_iter().filter(|op| op.status == OpStatus::Pending);
        live.map(|op| StagedOp {
            path: op.source_path,
            new_name: op.destination,
        })
        .collect()
    };
    groups
        .into_iter()
        .map(|summary| StagedGroup {
            ops: ops_of(summary.group.id),
            verb: summary.group.verb,
            title: summary.group.display_name,
            rationale: summary.group.rationale,
            destination: summary.group.destination.map(|place| place.wire().into_owned()),
        })
        .collect()
}

/// Everything the store metered: a run's store holds that run alone.
fn spent(conn: &Connection) -> Spent {
    let summed = "SELECT COALESCE(SUM(prompt_tokens), 0), COALESCE(SUM(cache_read_tokens), 0),
                         COALESCE(SUM(completion_tokens), 0), COALESCE(SUM(cost_micros), 0) FROM cost_meter";
    conn.query_row(summed, [], |row| {
        Ok(Spent {
            prompt_tokens: row.get(0)?,
            cache_read_tokens: row.get(1)?,
            completion_tokens: row.get(2)?,
            cost_micros: row.get(3)?,
        })
    })
    .expect("the store reads")
}
