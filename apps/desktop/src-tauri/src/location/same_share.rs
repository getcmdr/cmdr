//! Which volumes are proven one share, and which may answer for another: the rules live in
//! `cmdr-agent-tools` (`src/place/same_share.rs`) as methods on `VolumeFacts`. This module
//! holds the cells that build identities through the app's GUID parse.

#[cfg(test)]
#[path = "same_share_tests.rs"]
mod tests;
