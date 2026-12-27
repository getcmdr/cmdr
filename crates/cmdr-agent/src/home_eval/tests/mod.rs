//! The eval's own cells: free, on the fake model, in the normal lane.

mod ground;
mod run;
mod score;

use std::sync::Arc;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_main_db::types::TurnOrigin;
use cmdr_tools::ToolId;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::dispatcher::{Answered, CallLog, HomeDispatcher};
use super::ground::Ground;
use super::homes;
use crate::chat::runtime::{CallContext, ToolDispatcher};
use crate::llm::types::AgentToolCall;

/// The messy home, laid out, and calls on it one at a time.
struct Desk {
    ground: Arc<Ground>,
    dispatcher: HomeDispatcher,
    log: CallLog,
}

impl Desk {
    async fn new() -> Self {
        let ground = Arc::new(Ground::lay(Arc::new(homes::messy_downloads())).await);
        let conn = cmdr_main_db::open_write_connection(&ground.db_path()).expect("the store");
        let thread = crate::store::create_conversation(&conn, "Test thread", 0, None).expect("a thread");
        let log = CallLog::default();
        Self {
            dispatcher: HomeDispatcher::new(Arc::clone(&ground), thread, Arc::clone(&log)),
            ground,
            log,
        }
    }

    async fn call(&self, tool: ToolId, arguments: Value) -> Value {
        self.call_on(TurnOrigin::Text, tool, arguments).await
    }

    async fn call_on(&self, origin: TurnOrigin, tool: ToolId, arguments: Value) -> Value {
        let call = AgentToolCall {
            call_id: "call-1".to_string(),
            tool,
            arguments,
            reasoning: None,
        };
        let cancel = CancellationToken::new();
        let outcome = self
            .dispatcher
            .dispatch(
                &call,
                CallContext {
                    origin,
                    cancel: &cancel,
                },
            )
            .await;
        outcome.result.content
    }

    fn last_answer(&self) -> Answered {
        self.log.lock_ignore_poison().last().expect("a call").answer
    }
}
