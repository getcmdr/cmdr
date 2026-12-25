//! The activity view's backend (#198): what Ask Cmdr and outside clients decided, read, and wrote,
//! as one newest-first list.
//!
//! One surface over the stores that already keep a record (the proposal spine, the operation log,
//! the security log) plus `agent_activity` (v17) for the three things nothing else records: content
//! reads, memory writes, and quiet wakes. ❌ Never copy another store's rows into `agent_activity`:
//! the merge reads them where they live (`page.rs`). Depth: `DETAILS.md`.

pub mod page;
pub mod record;
pub mod wire;

#[cfg(test)]
mod tests;

use std::sync::OnceLock;
use std::time::Duration;

use tauri::AppHandle;
use tauri_specta::Event as _;

use crate::agent::store::activity::prune_activity;
use wire::{ActivityChanged, ActivityStore};

const LOG_TARGET: &str = "agent::activity";

/// How long a row of `agent_activity` lives. The other stores keep their own retention.
pub const RETENTION_AGE: Duration = Duration::from_secs(90 * 24 * 60 * 60);

/// The most rows `agent_activity` keeps, whatever their age. A row is a few hundred bytes, so this
/// caps the table at a few MB even for a wake loop that reads all day.
pub const RETENTION_ROWS: u64 = 20_000;

/// How often the prune runs after the one at launch.
const PRUNE_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

static APP: OnceLock<AppHandle> = OnceLock::new();

/// Tell every window the history moved in `store`. A no-op before [`start`] (every unit test).
pub fn announce(store: ActivityStore) {
    let Some(app) = APP.get() else { return };
    if let Err(e) = (ActivityChanged { store }).emit(app) {
        log::debug!(target: LOG_TARGET, "couldn't emit activity-changed: {e}");
    }
}

/// A proposal group moved: the view lists every group with where it stands. `lib.rs` hands this to
/// `suggested_ops`, which can't name this module.
pub fn on_suggestions_moved() {
    announce(ActivityStore::Proposals);
}

/// Wire the event and start the prune. From `agent::start`, once `main.db` is open.
pub fn start(app: &AppHandle, db_path: std::path::PathBuf) {
    let _ = APP.set(app.clone());
    // A security event about AI or an outside client is a new entry in the view.
    crate::security_log::subscribe(std::sync::Arc::new(|event, heard| {
        if heard == crate::security_log::Heard::Recorded && page::security_activity(event).is_some() {
            announce(ActivityStore::Security);
        }
    }));
    tauri::async_runtime::spawn(async move {
        let mut tick = tokio::time::interval(PRUNE_EVERY);
        loop {
            tick.tick().await;
            let path = db_path.clone();
            let _ = tauri::async_runtime::spawn_blocking(move || prune_now(&path)).await;
        }
    });
}

fn prune_now(db_path: &std::path::Path) {
    let conn = match crate::main_db::open_write_connection(db_path) {
        Ok(conn) => conn,
        Err(e) => {
            log::warn!(target: LOG_TARGET, "activity prune skipped: {e}");
            return;
        }
    };
    let age_ms = i64::try_from(RETENTION_AGE.as_millis()).unwrap_or(i64::MAX);
    let cutoff = record::now_ms().saturating_sub(age_ms);
    match prune_activity(&conn, cutoff, RETENTION_ROWS) {
        Ok(0) => {}
        Ok(gone) => log::debug!(target: LOG_TARGET, "pruned {gone} activity rows"),
        Err(e) => log::warn!(target: LOG_TARGET, "activity prune didn't run: {e}"),
    }
}
