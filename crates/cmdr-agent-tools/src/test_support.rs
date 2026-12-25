//! What the crate's cells build a call from: a [`Host`] over an engine of the test's own,
//! or over none, and a [`CallCtx`].

use cmdr_operation_log::types::Initiator;
use cmdr_operations::testing::TestOperations;
use tokio_util::sync::CancellationToken;

use crate::read::listing::Shaping;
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
        consent: crate::Consent::NobodyToAsk,
        agent: None,
        scope: None,
        walked: crate::WalkedPlaces::default(),
    }
}

/// The calendar a shaping cell speaks in: UTC, so a date reads the same on every machine.
pub(crate) static DAYS: cmdr_search::translate::FixedZone = cmdr_search::translate::FixedZone {
    today: time::macros::date!(2026 - 12 - 19),
    offset_secs: 0,
    switch_on: None,
};

/// A shaping over [`DAYS`] and the test budget.
pub(crate) fn shaping() -> Shaping<'static> {
    Shaping {
        budget: TEST_RESULT_TOKENS,
        days: &DAYS,
        names: names(),
        folders_first: true,
        links: crate::read::listing::LinkRows::Followed,
        kept_to_grant: false,
    }
}

/// The panes' English collator, built once for every cell.
pub(crate) fn names() -> std::sync::Arc<cmdr_collation::NameCollator> {
    static NAMES: std::sync::LazyLock<std::sync::Arc<cmdr_collation::NameCollator>> =
        std::sync::LazyLock::new(|| std::sync::Arc::new(cmdr_collation::NameCollator::new("en")));
    std::sync::Arc::clone(&NAMES)
}
