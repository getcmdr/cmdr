// The lint set this crate is held to lives in the workspace root's
// `[workspace.lints]`, opted into by `Cargo.toml`'s `lints.workspace = true`.
// `unused_crate_dependencies` can't go with them: it's judged per compilation
// unit, so it belongs on the lib alone.
#![warn(unused_crate_dependencies)]

//! The agent subsystem: the in-app AI agent whose first user-facing slice is
//! "Ask Cmdr", a chat rail.
//!
//! The subsystem is named after the persistent entity ("the agent"), not the
//! surface, so later proactive slices (proposals, notifications) grow here too.
//! Its modules:
//!
//! - `from_app`: what the assistant needs of the running app, connected once at launch.
//! - `llm`: the `AgentLlm` seam: the provider-agnostic trait, the deterministic fake, and the
//!   typed message-part model. The real one, over the person's AI service, is the app's (`agent_llm`).
//! - `store`: the conversations, messages, and spend in `cmdr_main_db`; `start(app)` opens it.
//! - `suggestion_answers`: what the user's answer to a suggestion does (the claim, the operation or the
//!   saved server it becomes, and what the agent learns).
//! - `line`: what the rail's tool line says about a call.
//! - `compact`: tool results as the model reads them, in fewer tokens than the stored JSON.
//! - `fence`: the markers untrusted text sits between in a prompt.
//! - `tool_gate`: the gated dispatch into `cmdr_tools`, the one choke point for an agent call.
//! - `chat`: the chat runtime and the pure context-assembly core.
//!
//! See `CLAUDE.md` for must-knows and `DETAILS.md` for the map.

pub mod activity;
pub mod chat;
pub(crate) mod compact;
pub mod fence;
pub mod from_app;
pub(crate) mod line;
pub mod llm;
pub mod outcomes;
pub mod pricing;
pub(crate) mod private_text;
pub mod prompts;
pub mod store;
pub mod suggestion_answers;
pub(crate) mod tool_gate;
pub(crate) mod types;
pub mod wake;

#[cfg(any(test, feature = "testing"))]
#[doc(hidden)]
pub mod home_eval;
#[cfg(test)]
mod test_support;
#[cfg(all(feature = "testing", not(test)))]
#[doc(hidden)]
pub mod testing;

use from_app::from_app;
use tauri::{AppHandle, Manager};

/// Follows Ask Cmdr's switch. The send gate reads it per send, but the wake loop's readiness is a
/// cached answer, so it's refreshed here. Switched off, every running turn stops too: the rail's
/// gate replaces the composer, Stop button and all.
pub fn follow_switch() {
    // Readiness first: a wake that still reads the old answer then has the stop ahead of it.
    wake::refresh_readiness();
    chat::cancel::stop_all_unless_on((from_app().settings.ask_cmdr)());
}

/// Open `main.db` and register the [`AgentDb`](cmdr_main_db::AgentDb) handle in managed state so the chat runtime
/// can read and write. Modeled on `operation_log_host::start`: the store owns the schema
/// lifecycle on open (migrate forward, recreate a genuinely unparseable file, or refuse a
/// downgrade). Failure is non-fatal — the app runs without the agent store rather than
/// refusing to start.
pub fn start(app: &AppHandle) {
    let data_dir = match (from_app().data_dir)() {
        Ok(dir) => dir,
        Err(e) => {
            log::warn!(target: "agent::store", "agent store not started: {e}");
            return;
        }
    };
    let db_path = cmdr_main_db::main_db_path(&data_dir);

    // Open the store to run the schema lifecycle; the returned handle is dropped (its
    // connection is only needed to migrate). The runtime opens its own connections from
    // the managed path.
    match store::open_main_db(&db_path) {
        Ok(store) => {
            // Exactly once per launch, before anything can read a proposal: an `approved`
            // group found on disk is one the app died mid-execution on, so it becomes
            // `interrupted` (the user's to re-approve or discard). ❌ This can't live in
            // `open_write_connection`, which runs on every connection open and would
            // reclassify a group that is genuinely executing right now.
            if let Err(e) = cmdr_main_db::proposals::recover_interrupted_groups(store.conn()) {
                log::warn!(target: "agent::store", "interrupted-proposal sweep didn't run: {e}");
            }
            // Right after it: a thread line still saying "running" outlived its operation, so it
            // gets the ending it had. Never "running…" forever.
            outcomes::settle_stale_thread_lines(store.conn());
            app.manage(cmdr_main_db::AgentDb::new(db_path.clone()));
            app.manage(cmdr_tools::propose::rename::AcceptedRenamePreflights::default());
            app.manage(cmdr_tools::propose::rename::RenameChecks::default());
            app.manage(cmdr_tools::propose::evidence::ImageFactsLedger::default());
            app.manage(cmdr_tools::propose::rename::PaneListingCuts::default());
            // Register the chat runtime against the same DB so the IPC command is a
            // thin pass-through (`app.state::<chat::runtime::ChatRuntime>()`).
            chat::runtime::register(app, db_path.clone());
            // The gates the wake loop reads are cached, and cloud consent lives in the DB that
            // just opened, so this is the first moment the answer can be anything but "no".
            wake::refresh_readiness();
            // Bring up the loop that owns the inbox, its write connection, and the timer.
            // Rollups the indexer's tap sent before now are already waiting in the channel and
            // get consumed as soon as the thread comes up.
            wake::start(app.clone(), db_path.clone(), data_dir.clone());
            // The activity view's push event and its own table's prune (launch, then periodic).
            activity::start(app, db_path.clone());
            log::debug!(target: "agent::store", "main.db ready at {}", cmdr_fs::log_private::LogPrivate::file_path(&db_path));
        }
        Err(e) => log::warn!(target: "agent::store", "main.db not opened: {e}"),
    }
}
