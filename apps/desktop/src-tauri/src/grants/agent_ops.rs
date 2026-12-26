//! This app's live operations by agent (`cmdr_agent_tools::granted::AgentOps`).

use std::sync::{Arc, LazyLock};

use cmdr_agent_tools::granted::AgentOps;

/// This app's.
pub(crate) fn agent_ops() -> &'static Arc<AgentOps> {
    static AGENT_OPS: LazyLock<Arc<AgentOps>> = LazyLock::new(Arc::default);
    &AGENT_OPS
}
