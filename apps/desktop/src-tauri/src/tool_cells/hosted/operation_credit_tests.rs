//! The app's credit seam over its real engine: the queue lets go of an entry by itself, through the
//! event the engine really sends.

use cmdr_operations::testing::QueuedOperationFixture;

use crate::operations_host::app_engine;
use crate::test_support::{wait_until, wait_until_async};
use cmdr_agent_tools::OperationCredit;
use cmdr_agent_tools::granted::AgentOps;
use cmdr_grants::AgentRef;
use cmdr_operation_log::types::OperationId;
use cmdr_tools::testing::hosted::operation_credit::*;
use std::sync::Arc;

const WAIT: std::time::Duration = std::time::Duration::from_secs(10);

fn agent() -> AgentRef {
    AgentRef {
        id: "00000000000000000000000000000001".parse().expect("an id"),
        name: "test-agent".into(),
        verified: false,
        client_name: None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_engines_own_event_ends_an_entry_and_a_queued_one_stays() {
    let ops = Arc::clone(crate::grants::agent_ops::agent_ops());
    let seam = AppOperationCredit::over(app_engine().clone(), Arc::clone(&ops));
    let fixture = QueuedOperationFixture::park_on(app_engine(), "credit-seam");
    let waiting = fixture.queued_id().clone();
    seam.credit(&waiting, &agent());
    seam.started(&waiting);
    assert_eq!(ops.agent_of(&waiting), Some(agent().id));

    app_engine().cancel_operation(&waiting);

    wait_until_async(WAIT, "the entry to go", || ops.agent_of(&waiting).is_none()).await;
}

/// An operation that failed before it reached the queue leaves nothing behind.
#[test]
fn an_operation_the_queue_never_held_leaves_nothing() {
    let ops = Arc::new(AgentOps::default());
    let seam = AppOperationCredit::over(app_engine().clone(), Arc::clone(&ops));
    let id = OperationId::from_wire("never-began");
    seam.credit(&id, &agent());
    assert_eq!(ops.agent_of(&id), Some(agent().id));
    seam.started(&id);
    wait_until(WAIT, "the entry to go", || ops.agent_of(&id).is_none());
}
