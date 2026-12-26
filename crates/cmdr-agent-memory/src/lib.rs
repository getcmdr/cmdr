// The lint set this crate is held to lives in the workspace root's
// `[workspace.lints]`, opted into by `Cargo.toml`'s `lints.workspace = true`.
// `unused_crate_dependencies` can't go with them: it's judged per compilation
// unit, so it belongs on the lib alone. `missing_docs` and `unreachable_pub` are
// this crate's own contract, as in every crate whose surface is capped.
#![warn(unused_crate_dependencies)]
#![warn(unreachable_pub)]
#![deny(missing_docs)]

//! What the agent remembers between threads: one small folder of Markdown it writes itself.
//!
//! [`MemoryStore`] is pure, parameterized on a root path and touching nothing else, so every rule it
//! holds is unit-testable against a `tempdir`. The host resolves the root (the app's `agent_memory.rs`).
//!
//! Depth, the two caps, and the injection surface: `DETAILS.md`.

mod jail;
mod lesson_weight;
mod outcomes;
mod refusal;
mod store;

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub use jail::shown_location;
pub use lesson_weight::LessonWeight;
pub use outcomes::{OUTCOMES_FILE, OUTCOMES_MAX_BYTES};
pub use refusal::{MemoryRefusal, MemoryRefusalKind};
#[cfg(any(test, feature = "testing"))]
pub use store::MEMORY_DIR_MAX_BYTES;
pub use store::{MemoryStore, MemoryWritten};

/// Where memory lives under the app data dir.
///
/// ⚠️ The app data dir, ❌ not `~/.cmdr/`: this is app-managed state rather than user config,
/// `app_data_dir()` is already the canonical per-OS path on all three platforms, and it
/// inherits `CMDR_DATA_DIR` isolation for free. Sharing the home dotfile would mean an E2E run
/// writing personal facts into the developer's real agent memory.
pub fn memory_root(data_dir: &Path) -> PathBuf {
    data_dir.join("ai").join("memory")
}

/// One memory file at one moment. Empty `text` says the file is gone or emptied since the copy
/// the thread carried, so the model stops relying on that copy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryNote {
    /// The file's name inside the memory folder, as the memory tools take it (`AGENTS.md`).
    pub file: String,
    /// What this turn carries of it, already cut to the turn's share of the budget.
    pub text: String,
}
