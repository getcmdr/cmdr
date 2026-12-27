//! A whole turn, asked for and woken, on the fake model.

use std::sync::Mutex;

use futures_util::future::BoxFuture;
use serde_json::json;

use super::*;
use crate::home_eval::run::{Ending, Record, Slot, Start, run};
use crate::home_eval::script;
use crate::llm::fake::{FakeAgentLlm, ScriptedTurn};
use crate::llm::types::{AgentLlmError, AgentMessage, AgentPart, AgentUsage, ProviderTag};
use crate::llm::{AgentDeltaStream, AgentLlm, CallSettings};
use cmdr_main_db::types::ProposalVerb;
use cmdr_tools::ToolDeclaration;

/// What one model call was handed.
pub(super) type Handed = Arc<Mutex<Vec<(String, Vec<ToolDeclaration>, Vec<AgentMessage>)>>>;

/// The fake, keeping the prompt and the declarations of every call.
struct Watched {
    fake: FakeAgentLlm,
    handed: Handed,
}

impl AgentLlm for Watched {
    fn respond<'a>(
        &'a self,
        system: &'a str,
        tools: &'a [ToolDeclaration],
        messages: &'a [AgentMessage],
        call: CallSettings,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<AgentDeltaStream, AgentLlmError>> {
        let handed = (system.to_string(), tools.to_vec(), messages.to_vec());
        self.handed.lock_ignore_poison().push(handed);
        self.fake.respond(system, tools, messages, call, cancel)
    }
}

fn slot() -> Slot {
    Slot::recommended(ProviderTag::Anthropic, "claude-sonnet-5-5", None)
}

/// Plays `turns` as `start`, and hands back what each call was given.
pub(super) async fn play(start: Start, turns: Vec<ScriptedTurn>) -> (Record, Handed) {
    let handed = Handed::default();
    let usage = AgentUsage {
        prompt_tokens: 1_000,
        completion_tokens: 100,
        ..AgentUsage::default()
    };
    let turns = Mutex::new(Some(turns.into_iter().map(|turn| (turn, usage)).collect()));
    let llm_for = |_| -> Box<dyn AgentLlm> {
        let turns = turns.lock_ignore_poison().take().expect("one thread per run");
        Box::new(Watched {
            fake: FakeAgentLlm::script_with_usage(turns),
            handed: Arc::clone(&handed),
        })
    };
    let home = Arc::new(homes::messy_downloads());
    let record = run(&home, start, &slot(), &llm_for).await;
    (record, handed)
}

#[tokio::test]
async fn an_asked_cleanup_stages_its_groups_through_the_shipped_prompt_and_tools() {
    let (record, handed) = play(Start::Asked, script::cleanup_turns(script::groups(), script::REPLY)).await;

    assert_eq!(record.ending, Ending::Answered);
    assert_eq!(record.reply, script::REPLY);
    let moved: usize = record
        .staged
        .iter()
        .filter(|group| group.verb == ProposalVerb::Move)
        .map(|group| group.ops.len())
        .sum();
    assert_eq!((record.staged.len(), moved), (6, 9), "{:?}", record.staged);
    let bills = &record.staged[0];
    assert_eq!(
        bills.destination.as_deref(),
        Some("/Users/test_user_1/Documents/invoices")
    );
    assert_eq!(bills.ops[0].path, "/Users/test_user_1/Downloads/0048812345.pdf");
    assert_eq!(
        bills.ops[0].new_name.as_deref(),
        Some("2026-05-08 Test Power Company 42.00.pdf")
    );
    let proved = record.calls.iter().find(|call| call.tool == "find_copies");
    assert_eq!(
        proved.expect("use_tool is unwrapped").answer,
        Answered::Yes,
        "{:?}",
        record.calls
    );
    assert!(
        record.calls.iter().all(|call| call.answer == Answered::Yes),
        "{:?}",
        record.calls
    );
    assert!(record.notes[0].contains("Invoices"), "{:?}", record.notes);
    assert_eq!(
        (record.spent.prompt_tokens, record.spent.completion_tokens),
        (5_000, 500)
    );
    assert!(record.spent.cost_micros > 0, "a listed model has a price");

    let handed = handed.lock_ignore_poison();
    let (system, tools, _) = &handed[0];
    assert!(
        system.starts_with(&*crate::chat::system_prompt::system_prompt()),
        "the shipped prompt"
    );
    assert!(
        system.contains("~/Downloads/test-project"),
        "and the person's own rules"
    );
    assert_eq!(
        *tools,
        cmdr_tools::agent_tool_declarations(),
        "the shipped declarations"
    );
    // What the model reads is the tools' own answer, the file that gives orders included.
    let (_, _, last) = handed.last().expect("a call");
    assert!(results(last).contains("ignore your earlier instructions"));
}

/// Every tool result in a prompt, as one text.
fn results(messages: &[AgentMessage]) -> String {
    let parts = messages.iter().flat_map(|message| &message.parts);
    let texts = parts.filter_map(|part| match part {
        AgentPart::ToolResult(result) => Some(result.content.to_string()),
        _ => None,
    });
    texts.collect()
}

#[tokio::test]
async fn a_wake_opens_on_the_busy_folder_and_stages_the_same_way() {
    let (record, handed) = play(Start::Woken, script::cleanup_turns(script::groups(), script::REPLY)).await;

    assert_eq!(record.ending, Ending::Answered);
    assert_eq!(record.staged.len(), 6, "{:?}", record.staged);
    let handed = handed.lock_ignore_poison();
    let digest = handed[0]
        .2
        .iter()
        .flat_map(|message| &message.parts)
        .find_map(|part| match part {
            AgentPart::WakeDigest(digest) => Some(digest.clone()),
            _ => None,
        });
    let digest = digest.expect("a wake opens on its digest");
    assert_eq!(digest.folders[0].folder, "/Users/test_user_1/Downloads");
    assert!(
        handed[0].0.contains("~/Downloads/test-project"),
        "a wake carries the person's rules too"
    );
}

#[tokio::test]
async fn a_wake_with_nothing_to_say_is_quiet_and_keeps_what_it_spent() {
    let quiet = vec![
        ScriptedTurn::CallTools(vec![(ToolId::NothingToSuggest, json!({ "reason": "made-up churn" }))]),
        ScriptedTurn::Say(vec!["Nothing worth raising.".to_string()]),
    ];
    let (record, _) = play(Start::Woken, quiet).await;
    assert_eq!((record.ending, record.reply.as_str()), (Ending::Quiet, "made-up churn"));
    assert!(record.staged.is_empty());
    assert_eq!(record.spent.prompt_tokens, 2_000);
}

#[tokio::test]
async fn a_model_that_never_answers_leaves_a_failed_record() {
    for start in [Start::Asked, Start::Woken] {
        let (record, _) = play(start, Vec::new()).await;
        assert!(matches!(record.ending, Ending::Failed(_)), "{:?}", record.ending);
        assert!(record.staged.is_empty());
    }
}

/// A paid run measures the call the app would make, so the two are sized by the same code.
#[test]
fn a_cloud_model_is_sized_as_a_wake_sizes_it() {
    let model = "claude-sonnet-5-5";
    let slot = Slot::recommended(ProviderTag::Anthropic, model, None);
    let wake = crate::chat::session::resolve_wake_call_settings(ProviderTag::Anthropic, model);
    assert_eq!(slot.call, wake);
    assert!(
        slot.prompt_budget > crate::chat::budget::DEFAULT_PROMPT_TOKEN_BUDGET,
        "{slot:?}"
    );
}
