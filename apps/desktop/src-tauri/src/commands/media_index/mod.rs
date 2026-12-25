//! The media-index IPC commands: the read/query surface (media_index Decision 8), plus the
//! coverage-CHANGING setters in [`policy`].
//!
//! Thin per the commands-layer rule: resolve the app data dir, open the
//! [`MediaIndex`](cmdr_index::media_index::read::MediaIndex) read API for the volume, and hand off the
//! query. `search/` reaches `media.db` ONLY through `MediaIndex` — this command layer is
//! that door, so no consumer takes a raw `rusqlite` dep on `media.db`.
//!
//! Query-time DB work runs OFF the synchronous IPC thread (`spawn_blocking`), since a
//! sync `#[tauri::command]` blocks the IPC handler (`src-tauri/CLAUDE.md`). The read
//! API answers from `media.db` directly, so it still returns results when the volume
//! is offline (a NAS unplugged) — proven by the read-API tests.
//!
//! ## The modules
//!
//! - [`search`]: OCR, tag, and semantic search, find-similar, dedup clusters.
//! - [`state`]: the honest per-volume enrichment state + the covered-count slider preview.
//! - [`reclaim`]: the outside-the-setting preview and the user-explicit prune.
//! - [`file_status`]: the per-file overlay and per-folder coverage badge.
//! - [`clip_model`]: the CLIP model's install state, download, and delete.
//! - [`thumbnail`]: `cmdr-media://` tokens for the results grid.
//! - [`policy`]: the setters that change WHAT gets indexed (scope, overrides, threshold).
//!
//! This file keeps only what more than one of them needs: the hit-limit clamp. The ONE
//! enabled-volume rule and the blocking budget are `crate::media_index_state`'s.

use cmdr_fs::volume::VolumeId;

mod clip_model;
mod file_status;
pub mod policy;
mod reclaim;
mod search;
mod state;
mod thumbnail;

// Glob re-exports so every command keeps its `commands::media_index::<name>` path in the
// `ipc.rs` manifest. They're globs on purpose: `#[tauri::command]` also
// generates two hidden macros per function (`__cmd__*`, `__tauri_command_name_*`) that
// `generate_handler!` resolves through the SAME path, so naming the items one by one
// would mean listing those macros too.
pub use clip_model::*;
pub use file_status::*;
pub use reclaim::*;
pub use search::*;
pub use state::*;
pub use thumbnail::*;

/// Kick a coalesced enrichment pass for every ready volume, resolving the managed
/// scheduler first.
///
/// The app-side half of `MediaScheduler::kick_all_ready_passes`: the scheduler lives in
/// Tauri state, which the subsystem can't reach. A no-op before the scheduler is managed
/// (an early call at startup).
pub(crate) fn kick_all_ready_passes_for(app: &tauri::AppHandle) {
    use tauri::Manager;
    if let Some(scheduler) = app.try_state::<std::sync::Arc<cmdr_index::media_index::scheduler::MediaScheduler>>() {
        scheduler.inner().kick_all_ready_passes();
    }
}

/// The default hit cap when the caller doesn't specify one, and the hard ceiling on
/// any caller-supplied limit (a photo-search grid never needs more, and it bounds the
/// query's work + payload).
const DEFAULT_LIMIT: u32 = 200;
const MAX_LIMIT: u32 = 1000;

/// Resolve the effective hit cap: a caller `None` takes [`DEFAULT_LIMIT`], and any
/// caller value is clamped to [`MAX_LIMIT`].
fn resolve_limit(limit: Option<u32>) -> usize {
    limit.unwrap_or(DEFAULT_LIMIT).min(MAX_LIMIT) as usize
}

/// The volume ids a command got from the frontend.
fn adopt_ids(volume_ids: Vec<String>) -> Vec<VolumeId> {
    volume_ids.into_iter().map(VolumeId::from_wire).collect()
}

#[cfg(test)]
mod tests;
