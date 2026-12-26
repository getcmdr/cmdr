//! Agent grants, the app's side (getcmdr/cmdr#1994, `docs/specs/agent-grants-plan.md`). The pure vocabulary
//! and rules live in `cmdr-grants`; this module is what binds them to the running app.
//!
//! Today that's who is calling and what their standing is ([`lookup()`]), what a grant's places are on this
//! computer ([`this_computer`]), and where grants are kept ([`store`]). The grant book and the request flow arrive with
//! later milestones.

pub(crate) mod agent_ops;
mod lookup;
pub(crate) mod store;
mod this_computer;
mod view;

pub(crate) use cmdr_agent_tools::granted::AgentCall;
pub(crate) use lookup::lookup;
pub(crate) use view::agent_view;
