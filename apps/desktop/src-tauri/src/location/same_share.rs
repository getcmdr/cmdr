//! Which volumes are proven one share, and which may answer for another: the rules live in
//! `cmdr-agent-tools` (`src/place/same_share.rs`) as methods on `VolumeFacts`. This module
//! re-exports `Via` and holds the cells that build identities through the app's GUID parse.

pub(crate) use cmdr_agent_tools::place::Via;

#[cfg(test)]
#[path = "same_share_tests.rs"]
mod tests;
