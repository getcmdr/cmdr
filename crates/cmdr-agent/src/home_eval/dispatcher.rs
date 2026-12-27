//! The fixture dispatcher: the shipped gate, the shipped tools, and the shipped result shaping, over a [`Ground`].

use std::sync::{Arc, Mutex};

use cmdr_agent_tools::{CallCtx, Consent, WalkedPlaces};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_operation_log::types::Initiator;
use cmdr_tools::AgentToolResult;
use cmdr_tools::standalone::{self, World};
use futures_util::future::{BoxFuture, FutureExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::ground::Ground;
use super::tree::NOW;
use crate::chat::runtime::{CallContext, ToolDispatchOutcome, ToolDispatcher};
use crate::llm::types::AgentToolCall;
use crate::tool_gate;

/// One call as it went past.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Called {
    /// Its wire name.
    pub tool: String,
    pub arguments: Value,
    pub answer: Answered,
}

/// How a call ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Answered {
    /// A real answer.
    Yes,
    /// The gate, the schema, or the tool turned it down.
    Refused,
    /// The tool needs the running app, which a synthetic home hasn't got.
    NeedsTheApp,
}

/// Every call a turn made, in order.
pub type CallLog = Arc<Mutex<Vec<Called>>>;

/// Runs a turn's calls over a [`Ground`], and keeps them.
pub struct HomeDispatcher {
    ground: Arc<Ground>,
    conversation_id: i64,
    log: CallLog,
}

impl HomeDispatcher {
    /// The dispatcher of `conversation_id`'s turn, writing what it sees into `log`.
    pub fn new(ground: Arc<Ground>, conversation_id: i64, log: CallLog) -> Self {
        Self {
            ground,
            conversation_id,
            log,
        }
    }

    async fn answer(&self, call: &AgentToolCall, turn: CallContext<'_>) -> (AgentToolResult, bool) {
        if let Some(refused) = tool_gate::refused_before_running(call, turn.origin) {
            return (refused, true);
        }
        let ground = &*self.ground;
        let arguments = at_home(&call.arguments, ground.home.description.root);
        let ctx = CallCtx {
            initiator: Initiator::Agent,
            cancel: turn.cancel.clone(),
            started: turn.origin.user_started(),
            consent: Consent::NotAsked,
            agent: None,
            scope: None,
            walked: WalkedPlaces::default(),
        };
        let world = World {
            now: NOW,
            facts: &ground.facts,
            volume: &ground.volume,
            volume_id: &ground.volume_id,
            selectors: &ground.selectors,
            host: &ground.host,
            call: &ctx,
            contents: &|path| ground.contents(path),
            same_size: &|size| ground.same_size(size),
            db_path: &ground.db_path(),
            conversation_id: self.conversation_id,
            memory: &ground.memory,
            data_dir: ground.data_dir(),
        };
        match standalone::execute(&world, &call.tool, &arguments).await {
            Some(answer) => (tool_gate::shaped(call, answer), true),
            None => (needs_the_app(call), false),
        }
    }
}

impl ToolDispatcher for HomeDispatcher {
    fn dispatch<'a>(&'a self, call: &'a AgentToolCall, turn: CallContext<'a>) -> BoxFuture<'a, ToolDispatchOutcome> {
        async move {
            let (mut result, has_it) = self.answer(call, turn).await;
            tool_gate::ensure_review_verdict(&call.tool, &mut result);
            let answer = match (has_it, result.reports_a_problem()) {
                (false, _) => Answered::NeedsTheApp,
                (true, true) => Answered::Refused,
                (true, false) => Answered::Yes,
            };
            self.log.lock_ignore_poison().push(Called {
                tool: call.tool.as_wire_name().to_string(),
                arguments: call.arguments.clone(),
                answer,
            });
            ToolDispatchOutcome { result, proposal: None }
        }
        .boxed()
    }

    fn memory_root(&self) -> Option<std::path::PathBuf> {
        Some(self.ground.memory.root().to_path_buf())
    }
}

/// The gate's own shape for a tool that can't run, so a model reads it as one more of those.
fn needs_the_app(call: &AgentToolCall) -> AgentToolResult {
    AgentToolResult {
        call_id: call.call_id.clone(),
        content: json!({
            "available": false,
            "requested": call.tool.as_wire_name(),
            "reason": "This tool isn't available in this session. Work with the others.",
        }),
        elided: false,
    }
}

/// `arguments` with every leading `~` read as `home`, where the app's path door would read it as this machine's.
fn at_home(arguments: &Value, home: &str) -> Value {
    match arguments {
        Value::String(text) if text == "~" => Value::String(home.to_string()),
        Value::String(text) => match text.strip_prefix("~/") {
            Some(rest) => Value::String(format!("{home}/{rest}")),
            None => arguments.clone(),
        },
        Value::Array(items) => items.iter().map(|item| at_home(item, home)).collect(),
        Value::Object(fields) => {
            let fields = fields.iter();
            fields.map(|(key, value)| (key.clone(), at_home(value, home))).collect()
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => arguments.clone(),
    }
}
