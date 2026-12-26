//! The app's answer to `SettledOps`: the terminal ring (`crates/cmdr-ui-state/src/terminal_ops.rs`) and its change
//! signal, which the sink bumps on every settle and every park.

use cmdr_agent_tools::{SettledOp, SettledOps};
use tokio::sync::watch;

use cmdr_ui_state::terminal_ops;

/// The process's one terminal ring.
pub(crate) struct AppSettledOps;

impl SettledOps for AppSettledOps {
    fn settled(&self, operation_id: &str) -> Option<SettledOp> {
        terminal_ops::lookup(operation_id).map(|op| op.outcome)
    }

    fn subscribe(&self) -> watch::Receiver<u64> {
        terminal_ops::subscribe()
    }
}
