//! `main.db`: the durable database the assistant, the tools, and `ai` share. This module is what all
//! three need of it: the file, its migration ladder, the connections, the proposal spine, the consent
//! records, and the typed words its columns hold ([`types`]). It names none of the three.
//!
//! What only the assistant reads and writes (conversations, messages, spend, the wake inbox) is SQL over
//! the same file in `crate::agent::store`; the schema of every table is here, in `migrations`.
//!
//! The app's second durable DB, a peer to `operation-log.db` in the app data dir
//! (agent decisions D1/D3). Like the operation log and unlike every disposable per-volume
//! cache here, it lives for years, so it carries a forward-migration ladder
//! (`migrations`) and refuses to wipe on a version bump. Full rationale: `DETAILS.md`.
//!
//! [`AgentStore`] owns the schema lifecycle (migrate on open; set aside and recreate only a
//! genuinely unparseable file; refuse a downgrade). Reads and writes go through
//! connections opened from the DB path (`connection`).

mod connection;
mod consent;
mod migrations;
pub mod proposals;
pub mod types;

use std::path::{Path, PathBuf};

use rusqlite::{Connection, ErrorCode};

pub use connection::open_read_connection;
pub(crate) use connection::open_write_connection;
#[cfg(test)]
pub(crate) use consent::set_legacy_ask_cmdr_consent_for_tests;
pub use consent::{ConsentRecord, ConsentRecordView, clear_cloud_ai_consent, get_consent, set_cloud_ai_consent};
#[cfg(test)]
pub(crate) use migrations::{MIGRATIONS, Migration, run_migrations};

/// The durable store's filename in the app data dir. Peer to `operation-log.db`.
pub const MAIN_DB_FILE: &str = "main.db";

/// Resolve the `main.db` path inside `data_dir`.
pub fn main_db_path(data_dir: &Path) -> PathBuf {
    data_dir.join(MAIN_DB_FILE)
}

/// Errors from the agent store.
#[derive(Debug, thiserror::Error)]
pub enum AgentStoreError {
    #[error("main.db sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("main.db io error: {0}")]
    Io(#[from] std::io::Error),
    /// The on-disk schema version is newer than this build's ladder (a downgrade).
    /// Refused, never destroyed — the newer DB may hold data this build can't represent.
    #[error("main.db schema downgrade (found v{found}, this build expects v{expected})")]
    SchemaDowngrade { found: u32, expected: u32 },
    /// A stored classification token didn't parse to a known enum variant (a newer
    /// schema wrote it, or corruption). Carried for logging only; never branched on for
    /// control flow.
    #[error("main.db undecodable token in {column}: {value:?}")]
    Decode { column: &'static str, value: String },
    /// A persisted `content_blocks` JSON value failed to parse back into the typed
    /// message-part model. Carried for logging only.
    #[error("main.db undecodable content_blocks: {0}")]
    ContentBlocks(serde_json::Error),
    /// A server group with no draft row, or one whose JSON won't decode. A server group's
    /// draft IS what it proposes, so the read fails closed rather than showing or saving a
    /// guess. Names the group, ❌ never the JSON, which holds a host and an account.
    #[error("main.db server group {group_id} has no readable draft ({problem:?})")]
    ServerDraft { group_id: i64, problem: ServerDraftProblem },
}

/// What's wrong with a server group's stored draft.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerDraftProblem {
    /// The group has no `proposal_server_drafts` row.
    Missing,
    /// The row's `draft` or `previous` isn't a `ServerDraft` this build reads.
    Undecodable,
    /// The row's `completion_note` isn't a `ServerSaveNote` token.
    UnknownNote,
}

/// The managed-state handle to `main.db`: the resolved DB path, plus connection factories
/// the chat runtime opens read/write connections from. Registered by `agent::start`. Held
/// as a path (not a live `Connection`, which isn't `Sync`); the chat runtime owns the write-connection
/// lifetime and single-writer discipline.
pub struct AgentDb {
    db_path: PathBuf,
}

impl AgentDb {
    /// The handle for the database at `db_path`.
    pub fn new(db_path: PathBuf) -> Self {
        Self { db_path }
    }

    /// The `main.db` path.
    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    /// Open a fresh read-only connection.
    pub fn open_read_connection(&self) -> Result<Connection, AgentStoreError> {
        open_read_connection(&self.db_path)
    }

    /// Open a fresh write connection (runs the migration ladder, idempotent).
    pub fn open_write_connection(&self) -> Result<Connection, AgentStoreError> {
        open_write_connection(&self.db_path)
    }
}

/// Is this a file we can never parse as a SQLite DB (garbage bytes, corrupt header)? The
/// one case where set-aside-and-recreate is the right move — matched on the typed sqlite
/// error code, never a message string.
fn is_unparseable(err: &AgentStoreError) -> bool {
    matches!(
        err,
        AgentStoreError::Sqlite(rusqlite::Error::SqliteFailure(e, _))
            if e.code == ErrorCode::NotADatabase || e.code == ErrorCode::DatabaseCorrupt
    )
}

/// A handle to `main.db`, owning a connection for direct reads and the schema lifecycle.
/// The chat runtime opens its own connections for the live read/write path.
pub struct AgentStore {
    conn: Connection,
}

impl AgentStore {
    /// Open (or create) the DB, migrating the schema forward to the current version. A
    /// downgrade is refused (returned as an error, DB untouched); a genuinely unparseable
    /// file is set aside and recreated fresh; a transient error (IO) propagates without
    /// destroying anything.
    pub fn open(db_path: &Path) -> Result<Self, AgentStoreError> {
        match Self::try_open(db_path) {
            Ok(store) => Ok(store),
            Err(AgentStoreError::SchemaDowngrade { found, expected }) => {
                log::warn!(
                    target: "agent::store",
                    "main.db is newer than this build (found v{found}, expected v{expected}); leaving it untouched"
                );
                Err(AgentStoreError::SchemaDowngrade { found, expected })
            }
            Err(e) if is_unparseable(&e) => {
                log::warn!(target: "agent::store", "main.db is unparseable ({e}); setting it aside and recreating");
                Self::set_aside_and_recreate(db_path)
            }
            Err(e) => Err(e),
        }
    }

    fn try_open(db_path: &Path) -> Result<Self, AgentStoreError> {
        let conn = open_write_connection(db_path)?;
        Ok(Self { conn })
    }

    fn set_aside_and_recreate(db_path: &Path) -> Result<Self, AgentStoreError> {
        // Kept beside the new DB, and the person hears it reset. A rename that doesn't happen
        // falls back to deleting, the one way forward.
        if db_path.exists()
            && crate::state_recovery::set_aside(db_path, crate::state_recovery::StateFile::ChatHistory).is_none()
        {
            // Through `sqlite_util`, which closes any cached read connection first:
            // Windows refuses to delete an open file (#1226).
            cmdr_fs::sqlite_util::delete_database(db_path)?;
        }
        if let Err(e) = cmdr_fs::sqlite_util::delete_sidecars(db_path) {
            log::warn!(target: "agent_store", "a sidecar of the set-aside main.db stayed: {e}");
        }
        Self::try_open(db_path)
    }

    /// Borrow the connection for direct reads and writes (the store handle owns a
    /// write-capable connection; tests use it directly).
    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// The current on-disk schema version.
    #[cfg(test)]
    pub fn schema_version(&self) -> Result<u32, AgentStoreError> {
        migrations::read_schema_version(&self.conn)
    }
}

#[cfg(test)]
pub(crate) mod tests;
