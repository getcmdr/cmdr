//! The tools' location resolver, re-exported from `cmdr-agent-tools` (`src/place/`), where
//! it lives Tauri-free so a core-only host resolves the same way. The app gathers the facts
//! it reads (`facts.rs`). The contract: `tools/DETAILS.md` § The location contract.

pub(crate) use cmdr_agent_tools::place::{
    IndexSources, LocationInput, LocationMiss, NearbyVolume, ResolvedLocation, RootSources, VolumeFact, VolumeFacts,
    resolve, volume_root,
};

#[cfg(test)]
#[path = "resolve_tests.rs"]
mod tests;
