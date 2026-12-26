//! Where this app instance keeps the agent's memory. What memory holds, and every rule about it:
//! `crates/cmdr-agent-memory/`.

use cmdr_agent_memory::{MemoryStore, memory_root};
use tauri::{AppHandle, Runtime};

/// This app instance's memory store, or `None` when the data dir can't be resolved (the same
/// non-fatal path `agent::start` takes: the app runs without the agent store rather than
/// refusing to launch).
pub fn store_for<R: Runtime>(app: &AppHandle<R>) -> Option<MemoryStore> {
    match crate::config::resolved_app_data_dir(app) {
        Ok(data_dir) => Some(MemoryStore::new(memory_root(&data_dir))),
        Err(e) => {
            log::warn!(target: "agent::memory", "memory is unavailable this session: {e}");
            None
        }
    }
}
