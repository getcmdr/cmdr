//! What the crate's cells build a call from: a [`Host`] over an engine of the test's own,
//! or over none, and a [`CallCtx`].

use cmdr_operation_log::types::Initiator;
use cmdr_operations::testing::TestOperations;
use tokio_util::sync::CancellationToken;

use crate::{CallCtx, Host};

/// The budget a test host cuts results to: the app's ceiling at the time of writing, so a cell
/// reads like a real call.
pub(crate) const TEST_RESULT_TOKENS: usize = 8_000;

/// A host over a fresh engine of the test's own, and that engine, for a cell that parks an
/// operation on it. Call inside a tokio runtime: the host takes the current one.
pub(crate) fn host_with_engine() -> (Host, TestOperations) {
    let engine = TestOperations::new();
    let host = Host::builder(tokio::runtime::Handle::current(), TEST_RESULT_TOKENS)
        .engine((*engine).clone())
        .build();
    (host, engine)
}

/// A host whose app hasn't installed an engine yet.
pub(crate) fn host_without_engine() -> Host {
    Host::builder(tokio::runtime::Handle::current(), TEST_RESULT_TOKENS).build()
}

/// A person-started agent call with nothing agreed.
pub(crate) fn agent_call() -> CallCtx {
    CallCtx {
        initiator: Initiator::Agent,
        cancel: CancellationToken::new(),
        started: true,
        agreed: None,
    }
}
