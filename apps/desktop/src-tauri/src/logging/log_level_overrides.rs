//! Process-global capture of the stdout chain's startup default + per-module overrides.
//! Populated by [`super::dispatch::init`] via [`record`]; read by the error reporter's bundle builder.

use std::sync::OnceLock;

/// `(default_level_str, [(module, level_str)])`. Stored verbatim so output is stable
/// regardless of `LevelFilter`'s `Debug`/`Display` formatting choices.
static SNAPSHOT: OnceLock<(String, Vec<(String, String)>)> = OnceLock::new();

/// Called once from `logging::dispatch::init` after RUST_LOG parsing. Subsequent
/// calls are no-ops; `OnceLock::set` returns `Err` after the first set.
pub fn record(default_level: log::LevelFilter, overrides: Vec<(String, log::LevelFilter)>) {
    let default_str = format!("{default_level:?}").to_lowercase();
    let entries: Vec<(String, String)> = overrides
        .into_iter()
        .map(|(m, l)| (m, format!("{l:?}").to_lowercase()))
        .collect();
    let _ = SNAPSHOT.set((default_str, entries));
}

pub(crate) fn snapshot() -> (String, Vec<(String, String)>) {
    SNAPSHOT
        .get()
        .cloned()
        .unwrap_or_else(|| ("info".to_string(), Vec::new()))
}
