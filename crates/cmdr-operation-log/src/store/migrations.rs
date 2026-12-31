//! The forward-migration ladder — the first in this codebase, and the template
//! future durable DBs follow.
//!
//! Every other on-disk store here is delete-and-recreate on a version bump (the
//! drive index, `importance.db`) because it's a disposable cache. The operation
//! log lives for years, so it can't wipe on a schema change: it migrates
//! forward. [`migrate_to_current`] compares the stored `meta.schema_version` against
//! the ladder and, for each step newer than the stored version, runs that step's
//! `up` inside a transaction and bumps the version — stepwise, so a crash between
//! steps leaves a consistent intermediate version the next open resumes from.
//!
//! Rules the ladder enforces:
//! - **Never destroy on a version gap.** A stored version *older* than the ladder
//!   migrates up. A stored version *newer* than the ladder (a downgrade — the
//!   user ran a newer build, then an older one) is refused with
//!   [`OperationLogStoreError::SchemaDowngrade`], never wiped: the newer DB may
//!   hold data this build can't represent, and destroying it loses the user's
//!   history. Delete-and-recreate is reserved for a genuinely unparseable file
//!   (see `OperationLogStore::open`).
//! - **Each step is one transaction.** `ALTER TABLE` / backfill / index creation
//!   for version N, then the version stamp to N, commit together — so a reader
//!   never sees version N with N's schema half-applied.
//!
//! Adding a migration: append a [`Migration`] with the next version and an `up`
//! that transforms the previous schema in place. Never edit a shipped step
//! (users' DBs already ran it); never renumber. The `up` runs against whatever
//! the prior steps produced, so it must be written against that shape, not the
//! latest structs.

use rusqlite::{Connection, Transaction, TransactionBehavior};

use super::OperationLogStoreError;

/// One forward step in the ladder: bring the schema from `version - 1` to
/// `version`. `up` runs inside a transaction the runner owns; it must be
/// idempotent-safe only in the sense that it never runs twice for one DB (the
/// runner gates on the stored version).
pub(crate) struct Migration {
    /// The schema version this step produces. Strictly increasing across the
    /// ladder; the highest is the current version.
    pub version: u32,
    /// A short human note for the dump bin and logs. Not load-bearing.
    pub description: &'static str,
    /// Transform the schema from the prior version to [`version`](Self::version).
    pub up: fn(&Transaction<'_>) -> rusqlite::Result<()>,
}

/// The production ladder. Version 1 creates the whole initial schema; later
/// schema changes append steps here.
pub(crate) const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        description: "initial schema: dirs, operations, operation_items",
        up: migrate_v1_initial,
    },
    Migration {
        version: 2,
        description: "operation_items.rollback_skip_reason: why a rollback left an item alone",
        up: migrate_v2_rollback_skip_reason,
    },
    Migration {
        version: 3,
        description: "dirs identity on the exact name, so case and normalization twins stop merging",
        up: migrate_v3_dirs_identity_exact,
    },
    Migration {
        version: 4,
        description: "operation_items.dest_inode + dest_birth_ns: which node an item landed as",
        up: migrate_v4_dest_identity,
    },
    Migration {
        version: 5,
        description: "operation_items.tags_before + tags_after: a tag write's prior and written Finder-tags value",
        up: migrate_v5_tags_change,
    },
    Migration {
        version: 6,
        description: "operation_tree_dirs summary, per-folder item indexes, self_dir_id, tree_summary, outcome_generation",
        up: migrate_v6_tree_summary,
    },
    Migration {
        version: 7,
        description: "operation_items.attrs_before + attrs_after: an attributes change's prior and resulting values",
        up: migrate_v7_attributes_change,
    },
    Migration {
        version: 8,
        description: "operation_originals + operations.originals_total/original_held_by: what a compress packed, for its undo to check",
        up: migrate_v8_packed_originals,
    },
    Migration {
        version: 9,
        description: "operation_items.source_mtime: the original's own date, for a copy's undo to check",
        up: migrate_v9_source_mtime,
    },
    Migration {
        version: 10,
        description: "operation_items.came_home: a move back whose file is home while its moved copy stayed",
        up: migrate_v10_came_home,
    },
    Migration {
        version: 11,
        description: "operation_agents: which outside agent an operation is credited to",
        up: migrate_v11_operation_agents,
    },
    Migration {
        version: 12,
        description: "operation_items.outcome may read pending: a metadata write recorded before it happens",
        up: migrate_v12_pending_outcome,
    },
    // ❗ 13 and 14 are taken: [`HOLDS_AN_EDIT`] and [`HOLDS_A_PARTLY_DONE`]. The next step is 15.
];

/// The version of a journal that holds an `edit` operation (a server's file edited in the person's own
/// app, one row per session), which can be not rollbackable because of its original (#2577).
///
/// ❗ No step of the ladder, and stamped only by the transaction that writes the first such entry
/// ([`stamp_holds_an_edit`]). An older build fails its whole History on a kind or a reason it doesn't
/// know, so it has to refuse a journal with one; but on the ladder, the number would hide the history of
/// everybody who goes back a version, also of those who never edited such a file. It changes no table.
pub(crate) const HOLDS_AN_EDIT: u32 = 13;

/// The version of a journal that holds an operation that ended `partly_done` (#261). Like
/// [`HOLDS_AN_EDIT`]: no step, stamped by the transaction that writes the first such ending
/// ([`stamp_holds_a_partly_done`]), so an older build refuses the file, ❌ never reads the job as done.
pub(crate) const HOLDS_A_PARTLY_DONE: u32 = 14;

/// The columns of `operations` outside the ladder, each with its type.
///
/// ❗ Outside it on purpose: a step's number makes every earlier version refuse the whole log after a
/// downgrade, and none has to refuse these. 0.66.0 names the columns it reads and writes, so it skips
/// them, and a row it writes leaves them NULL, which reads as "not known". Only a nullable column that
/// no earlier version has to understand may go this way; ❌ never one that changes what another column
/// means. A later step must not add one again.
///
/// **No backfill**: nothing in an older row says either.
/// - `items_skipped`: how many items the operation left out (#2549).
/// - `ways`: where the folders a transfer ran between really were (`ways.rs`, #2596).
/// - `originals_kept`: how many of a move's items it only copied so far (`writer/originals_left.rs`, #2552).
/// - `items_brought_before`: how many of `items_skipped` an earlier run of the job had brought (#261).
/// - `files_not_transferred`: how many files a copy or move left behind for a failure (`not_transferred.rs`, #261).
/// - `retried_as`: the operation a Retry of this one started (`writer/retried.rs`, #261).
/// - `job`, `job_run`, `stopped_on_purpose`: what it was doing and whether somebody stopped it, for the
///   message after a crash (`job_notes.rs`, #2670).
/// - `left_out`: what the job left out, whyever, and whether its last writes were confirmed, as the host wrote it
///   down (`writer/left_out.rs`, #1995).
const BESIDE_THE_LADDER: [(&str, &str); 10] = [
    ("items_skipped", "INTEGER"),
    ("ways", "TEXT"),
    ("originals_kept", "INTEGER"),
    ("items_brought_before", "INTEGER"),
    ("files_not_transferred", "INTEGER"),
    ("retried_as", "TEXT"),
    ("job", "TEXT"),
    ("job_run", "TEXT"),
    ("stopped_on_purpose", "INTEGER"),
    ("left_out", "TEXT"),
];

/// Bring a journal up to what this build reads and writes: the ladder, then the columns and the table outside it.
pub(crate) fn migrate_to_current(conn: &Connection) -> Result<(), OperationLogStoreError> {
    climb(conn, MIGRATIONS, HOLDS_A_PARTLY_DONE)?;
    for (name, kind) in BESIDE_THE_LADDER {
        add_beside_the_ladder(conn, name, kind)?;
    }
    conn.execute_batch(super::not_transferred::TABLE)?;
    conn.execute_batch(super::job_notes::WAITING)?;
    Ok(())
}

/// Marks the journal as one that holds an edit. ❗ `tx` is the transaction that writes the entry, so no
/// crash leaves one without the other.
pub(crate) fn stamp_holds_an_edit(tx: &Connection) -> Result<(), OperationLogStoreError> {
    stamp_at_least(tx, HOLDS_AN_EDIT)
}

/// Marks the journal as one that holds a partly done operation, in the transaction `tx` that writes it.
pub(crate) fn stamp_holds_a_partly_done(tx: &Connection) -> Result<(), OperationLogStoreError> {
    stamp_at_least(tx, HOLDS_A_PARTLY_DONE)
}

fn stamp_at_least(tx: &Connection, version: u32) -> Result<(), OperationLogStoreError> {
    if read_schema_version(tx)? < version {
        stamp_schema_version(tx, version)?;
    }
    Ok(())
}

/// Add the column where it's missing. Constant-time.
fn add_beside_the_ladder(conn: &Connection, name: &str, kind: &str) -> Result<(), OperationLogStoreError> {
    if has_column(conn, name)? {
        return Ok(());
    }
    // The write lock first, then the look again: another process may have added it since.
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    if !has_column(&tx, name)? {
        tx.execute_batch(&format!("ALTER TABLE operations ADD COLUMN {name} {kind};"))?;
    }
    tx.commit()?;
    Ok(())
}

fn has_column(conn: &Connection, name: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM pragma_table_info('operations') WHERE name = ?1)",
        [name],
        |row| row.get(0),
    )
}

/// The meta key holding the integer schema version (as text). Absent ⇒ 0 (a
/// fresh DB that hasn't run any step). The migration anchor.
pub(crate) const SCHEMA_VERSION_KEY: &str = "schema_version";

/// Run the ladder against `conn`, bringing the stored schema version up to the
/// highest in `migrations`. Bootstraps the `meta` table first (the anchor lives
/// outside the ladder). Refuses a downgrade; never destroys.
///
/// Parameterized over `migrations` so the ladder mechanism is tested with
/// synthetic steps independent of the production schema. `reads`: the newest version this build
/// reads, where that's more than the ladder's last step.
fn climb(conn: &Connection, migrations: &[Migration], reads: u32) -> Result<(), OperationLogStoreError> {
    bootstrap_meta(conn)?;
    let current = read_schema_version(conn)?;
    let target = migrations.iter().map(|m| m.version).max().unwrap_or(0).max(reads);

    if current > target {
        // A downgrade: the DB was written by a newer build. Refuse — never
        // destroy a newer DB (it may hold data we can't represent). The caller
        // surfaces this; the file stays untouched.
        return Err(OperationLogStoreError::SchemaDowngrade {
            found: current,
            expected: target,
        });
    }

    // Apply each pending step, oldest first, each in its own transaction so a
    // crash between steps leaves a consistent intermediate version.
    let mut pending: Vec<&Migration> = migrations.iter().filter(|m| m.version > current).collect();
    pending.sort_by_key(|m| m.version);
    for migration in pending {
        // The ladder runs while the app launches, so a slow step is a slow launch:
        // every step logs what it cost.
        let started = cmdr_fs::rt::now();
        // The write lock first, then the version again: another process may have run this step
        // since we read it, and running it twice would fail and leave us without a history.
        let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
        if read_schema_version(&tx)? >= migration.version {
            continue;
        }
        (migration.up)(&tx)?;
        stamp_schema_version(&tx, migration.version)?;
        tx.commit()?;
        log::info!(
            target: "operation_log",
            "operation-log DB migrated to schema v{} ({}) in {:.1?}",
            migration.version,
            migration.description,
            cmdr_fs::rt::since(started)
        );
    }
    Ok(())
}

/// [`climb`], for a build that reads nothing past its ladder: every one before [`HOLDS_AN_EDIT`].
#[cfg(test)]
pub(crate) fn run_migrations(conn: &Connection, migrations: &[Migration]) -> Result<(), OperationLogStoreError> {
    climb(conn, migrations, 0)
}

/// Stamp the schema version into `meta`. Runs inside the migration step's
/// transaction so the version and the schema change commit atomically.
fn stamp_schema_version(conn: &Connection, version: u32) -> Result<(), OperationLogStoreError> {
    conn.execute(
        "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)",
        rusqlite::params![SCHEMA_VERSION_KEY, version.to_string()],
    )?;
    Ok(())
}

/// Create the `meta` key/value table if absent. Idempotent and safe on every
/// open; it's the anchor the ladder reads the version from.
fn bootstrap_meta(conn: &Connection) -> Result<(), OperationLogStoreError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS meta (
            key   TEXT PRIMARY KEY,
            value TEXT NOT NULL
        ) WITHOUT ROWID;",
    )?;
    Ok(())
}

/// Read the stored schema version (absent ⇒ 0).
pub(super) fn read_schema_version(conn: &Connection) -> Result<u32, OperationLogStoreError> {
    let mut stmt = conn.prepare_cached("SELECT value FROM meta WHERE key = ?1")?;
    let mut rows = stmt.query_map(rusqlite::params![SCHEMA_VERSION_KEY], |row| row.get::<_, String>(0))?;
    match rows.next() {
        Some(Ok(v)) => Ok(v.parse::<u32>().unwrap_or(0)),
        Some(Err(e)) => Err(e.into()),
        None => Ok(0),
    }
}

/// Version 1: the initial schema. Interned `dirs`, grouped `operations`, per-item
/// `operation_items`. All classification columns are TEXT tokens
/// ([`super::super::types`]) so the DB stays `sqlite3`-inspectable.
fn migrate_v1_initial(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "
        -- Interned directory prefixes. A 1M-file op under one tree shares a
        -- handful of dirs; interning stores each hot dir once, forever. Item
        -- rows reference a dir_id + a leaf name. `parent_dir_id` is NULL only for
        -- a volume-root row (name ''). The UNIQUE identity uses IFNULL so the two
        -- root interns of one volume dedupe despite SQLite treating NULLs as
        -- distinct in a plain UNIQUE.
        CREATE TABLE dirs (
            dir_id        INTEGER PRIMARY KEY,
            volume_id     TEXT    NOT NULL,
            parent_dir_id INTEGER REFERENCES dirs(dir_id),
            name          TEXT    NOT NULL,
            name_folded   TEXT    NOT NULL
        );
        CREATE UNIQUE INDEX dirs_identity
            ON dirs (volume_id, IFNULL(parent_dir_id, 0), name_folded);

        -- One row per user-level operation, 1:1 with the pipeline's operation_id.
        CREATE TABLE operations (
            op_id                   TEXT    PRIMARY KEY,
            kind                    TEXT    NOT NULL,
            archive_subkind         TEXT,
            initiator               TEXT    NOT NULL,
            execution_status        TEXT    NOT NULL,
            rollback_state          TEXT    NOT NULL,
            not_rollbackable_reason TEXT,
            rolls_back_op_id        TEXT    REFERENCES operations(op_id),
            source_volume_id        TEXT,
            dest_volume_id          TEXT,
            started_at              INTEGER NOT NULL,
            ended_at                INTEGER,
            item_count              INTEGER NOT NULL DEFAULT 0,
            items_done              INTEGER NOT NULL DEFAULT 0,
            bytes_total             INTEGER NOT NULL DEFAULT 0,
            search_coverage         TEXT    NOT NULL DEFAULT 'full',
            search_coverage_reason  TEXT,
            dev_summary             TEXT
        ) WITHOUT ROWID;
        CREATE INDEX operations_ended_at ON operations (ended_at);
        CREATE INDEX operations_rolls_back ON operations (rolls_back_op_id)
            WHERE rolls_back_op_id IS NOT NULL;

        -- Per-item rows. A directory the op created is a first-class row
        -- (entry_type = dir) sequenced after its contents, so a seq DESC rollback
        -- removes files before the dirs that held them.
        CREATE TABLE operation_items (
            item_id            INTEGER PRIMARY KEY,
            op_id              TEXT    NOT NULL REFERENCES operations(op_id),
            seq                INTEGER NOT NULL,
            entry_type         TEXT    NOT NULL,
            row_role           TEXT    NOT NULL,
            source_dir_id      INTEGER NOT NULL REFERENCES dirs(dir_id),
            source_name        TEXT    NOT NULL,
            source_name_folded TEXT    NOT NULL,
            dest_dir_id        INTEGER REFERENCES dirs(dir_id),
            dest_name          TEXT,
            dest_name_folded   TEXT,
            size               INTEGER,
            mtime              INTEGER,
            outcome            TEXT    NOT NULL,
            overwrote          INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX operation_items_op_seq ON operation_items (op_id, seq);
        CREATE INDEX operation_items_source_name ON operation_items (source_name_folded);
        CREATE INDEX operation_items_dest_name ON operation_items (dest_name_folded)
            WHERE dest_name_folded IS NOT NULL;
        ",
    )
}

/// Version 2: record WHY a rollback left an item alone, per item.
///
/// Nullable, no default, and **no backfill**. A v1 row's skip carries no recorded
/// reason, and inventing one (a "plausible" default) would put a fabricated fact in the
/// user's history; NULL reads as "reason not recorded", which is the truth. Only the
/// rollback engine writes it (see `types::SkipReason`), so a `Skipped` outcome from any
/// other path stays NULL too. No index: it's read per item alongside the row, never
/// filtered on.
fn migrate_v2_rollback_skip_reason(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch("ALTER TABLE operation_items ADD COLUMN rollback_skip_reason TEXT;")
}

/// Version 3: the `dirs` identity becomes the EXACT `name`; `name_folded` stays as a
/// plain column.
///
/// The folded identity merged `/srv/Media` and `/srv/media` into one row spelled
/// whichever came first, so on a case-sensitive volume a rollback acted on the wrong
/// twin (#527). The log can't know a volume's case rules, so the only safe identity
/// is the spelling the filesystem handed us.
///
/// **No row split.** A row a v2 build merged kept only its first spelling, and nothing
/// recorded which items meant the other one, so there's nothing to split it by. Those
/// rows stay as they are (and stay unique under the exact identity, being a subset of
/// a folded-unique set); only new interns stop merging.
fn migrate_v3_dirs_identity_exact(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "DROP INDEX dirs_identity;
         CREATE UNIQUE INDEX dirs_identity
             ON dirs (volume_id, IFNULL(parent_dir_id, 0), name);",
    )
}

/// Version 4: record WHICH node an item landed as at its dest, beside the dest's name.
///
/// The Trash hands a freed name to the next item trashed under it, so an undo that
/// checked only the in-Trash path could bring back a stranger (#535). The pair is a
/// `cmdr_fs::volume::NodeIdentity`: `dest_inode` bit-cast to SQLite's signed integer,
/// `dest_birth_ns` as is; both set or both NULL.
///
/// Nullable, no default, and **no backfill**: the node a v3 row's item landed as was
/// never read, and nothing on disk can tell us now. NULL reads as "identity not
/// recorded", and the rollback keeps its older checks for such a row. No index: it's
/// read per item alongside the row, never filtered on.
fn migrate_v4_dest_identity(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "ALTER TABLE operation_items ADD COLUMN dest_inode INTEGER;
         ALTER TABLE operation_items ADD COLUMN dest_birth_ns INTEGER;",
    )
}

/// Version 5: record a tag write's Finder-tags value before and after, per file, as the
/// raw xattr bytes (`cmdr_fs::entry::TagsChange`).
///
/// The undo writes `tags_before` back only while the file still reads `tags_after`, so a
/// file retagged since keeps its new tags. Both set or both NULL; only a `tag` op's rows
/// set them. Nullable, no default, and **no backfill**: no older row is a tag write. No
/// index: read per item alongside the row, never filtered on.
fn migrate_v5_tags_change(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "ALTER TABLE operation_items ADD COLUMN tags_before BLOB;
         ALTER TABLE operation_items ADD COLUMN tags_after BLOB;",
    )
}

/// Version 6: what the Operation log's item tree reads, so a 2M-item operation opens
/// by reading a handful of rows (`DETAILS.md` § "Tree summary").
///
/// - `operations.tree_summary`: the `TreeSummaryState` token, `built` once the op's
///   `operation_tree_dirs` rows are exact. NULL for every op journaled before this
///   step: nothing is backfilled here, so the launch pays no per-op work; an old op's
///   summary is built on demand, the first time someone opens its tree.
/// - `operations.outcome_generation`: bumped inside every item-outcome transaction,
///   so a backfill that read the op before a rollback landed can tell.
/// - `operation_items.self_dir_id`: a DIR row's own folder on the op's tree axis,
///   interned by the writer. NULL on older rows (the backfill fills it) and on FILE
///   rows.
/// - `operation_tree_dirs`: per (op, axis folder) subtree totals, every column a pure
///   function of row fields.
///
/// Every part of it is constant-time on any journal. The two item indexes the tree's
/// folder listings read are NOT here: building them scales with the journal (5.35 s on
/// 4M rows), and this ladder runs on the app's main thread before the window can show,
/// so the writer builds them after open (`tree_indexes.rs`).
fn migrate_v6_tree_summary(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "ALTER TABLE operations ADD COLUMN tree_summary TEXT;
         ALTER TABLE operations ADD COLUMN outcome_generation INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE operation_items ADD COLUMN self_dir_id INTEGER REFERENCES dirs(dir_id);

         CREATE TABLE operation_tree_dirs (
             op_id                 TEXT    NOT NULL REFERENCES operations(op_id),
             dir_id                INTEGER NOT NULL REFERENCES dirs(dir_id),
             parent_dir_id         INTEGER REFERENCES dirs(dir_id),
             name_folded           TEXT    NOT NULL,
             self_seq              INTEGER,
             child_dirs            INTEGER NOT NULL DEFAULT 0,
             direct_files          INTEGER NOT NULL DEFAULT 0,
             files                 INTEGER NOT NULL DEFAULT 0,
             bytes                 INTEGER NOT NULL DEFAULT 0,
             units_selectable      INTEGER NOT NULL DEFAULT 0,
             unit_files_selectable INTEGER NOT NULL DEFAULT 0,
             unit_bytes_selectable INTEGER NOT NULL DEFAULT 0,
             units_rolled_back     INTEGER NOT NULL DEFAULT 0,
             units_held_back       INTEGER NOT NULL DEFAULT 0,
             units_unfinished      INTEGER NOT NULL DEFAULT 0,
             housekeeping_waiting  INTEGER NOT NULL DEFAULT 0,
             PRIMARY KEY (op_id, dir_id)
         ) WITHOUT ROWID;
         CREATE INDEX operation_tree_dirs_children
             ON operation_tree_dirs (op_id, parent_dir_id, name_folded);",
    )
}

/// Version 7: record an attributes change's values before and after, per item, as JSON text
/// (`store/attributes_codec.rs`, the one place that spells it).
///
/// The undo writes `attrs_before` back only while the item still reads `attrs_after`, so an
/// item changed since keeps its new attributes. Both set or both NULL; only an `attributes`
/// op's rows set them. TEXT, not a packed integer, so `sqlite3` reads a row as is. Nullable,
/// no default, and **no backfill**: no older row is an attributes change. No index: read per
/// item alongside the row, never filtered on.
fn migrate_v7_attributes_change(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "ALTER TABLE operation_items ADD COLUMN attrs_before TEXT;
         ALTER TABLE operation_items ADD COLUMN attrs_after TEXT;",
    )
}

/// Version 8: record what a compress packed, so its undo can prove the originals are still
/// there before it deletes the archive (#2185).
///
/// - `operation_originals`: one row per packed entry, its folder interned like an item's,
///   with the size and date it was packed at.
/// - `operations.originals_total`: how many there are, given by the driver. The undo needs
///   exactly that many rows, so a dropped one keeps the archive.
/// - `operations.original_held_by`: the `seq` of the original that kept the archive when the
///   compress was last undone, for the history to name.
///
/// Nullable, no default, and **no backfill**: nothing says what an older compress packed,
/// so its total reads NULL and its undo keeps the archive. No index on the names: only the
/// undo reads them, by operation. `dir_id` carries no foreign key, because deleting a `dirs`
/// row would then scan this table for it; `gc_orphan_dirs` keeps the folders it names.
/// Constant-time on any journal.
fn migrate_v8_packed_originals(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "ALTER TABLE operations ADD COLUMN originals_total INTEGER;
         ALTER TABLE operations ADD COLUMN original_held_by INTEGER;

         CREATE TABLE operation_originals (
             op_id      TEXT    NOT NULL REFERENCES operations(op_id),
             seq        INTEGER NOT NULL,
             entry_type TEXT    NOT NULL,
             dir_id     INTEGER NOT NULL,
             name       TEXT    NOT NULL,
             size       INTEGER,
             mtime      INTEGER,
             PRIMARY KEY (op_id, seq)
         ) WITHOUT ROWID;",
    )
}

/// Version 9: record a copied file's ORIGINAL's own date, beside `mtime`, which on most rows is
/// the landed copy's (#2222).
///
/// Undoing a copy deletes it for good, so it needs to know the original wasn't saved again since,
/// also at the same size. Nullable, no default, and **no backfill**: a row from before says
/// nothing of its original's date, except where both ends were on a local path, whose `mtime` is
/// that date (`rollback/originals.rs` reads it there). No index: read per item alongside the
/// row, never filtered on. Constant-time on any journal.
fn migrate_v9_source_mtime(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch("ALTER TABLE operation_items ADD COLUMN source_mtime INTEGER;")
}

/// Version 10: remember a move back that got halfway, its file home and its moved copy still
/// there, as JSON text (`store/came_home.rs`, the one place that spells it) (#2299).
///
/// The next undo deletes the moved copy only when this proves both files are the two it left.
/// Only the rollback engine writes it, on the original op's rows. Nullable, no default, and
/// **no backfill**: an older half-done row can't say what came home, so its undo finds the
/// place taken and keeps both files, as it always did. No index: read per item alongside the
/// row, never filtered on. Constant-time on any journal.
fn migrate_v10_came_home(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch("ALTER TABLE operation_items ADD COLUMN came_home TEXT;")
}

/// Version 11: record WHICH outside agent an operation is credited to (#1994), beside its
/// `initiator`, which says only that one did (`aiClient`).
///
/// A side table, so the write engine stays blind to agents: the host credits an operation
/// through the writer, and only a credited one has a row. `agent_id` is a hash of what the OS
/// proves; `agent_label` the name it proves, `verified` how far to trust that name; and
/// `client_name` only what the agent calls itself.
///
/// The row goes with its operation (`ON DELETE CASCADE`: every connection enforces foreign
/// keys). **No backfill**: an older operation never recorded its agent, so it reads as having
/// none. Constant-time on any journal.
fn migrate_v11_operation_agents(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "CREATE TABLE operation_agents (
             op_id       TEXT    PRIMARY KEY REFERENCES operations(op_id) ON DELETE CASCADE,
             agent_id    TEXT    NOT NULL,
             agent_label TEXT    NOT NULL,
             verified    INTEGER NOT NULL,
             client_name TEXT
         ) WITHOUT ROWID;
         CREATE INDEX operation_agents_agent ON operation_agents (agent_id);",
    )
}

/// Version 12: a row's `outcome` may read `pending`: a tag write or an attributes change is
/// recorded before it happens (#2139).
///
/// Nothing to transform: `outcome` is free text, and no older row is pending. The step is here for
/// its number alone. An older build can't read the token, and would show or drop such a row, so it
/// has to refuse the file.
fn migrate_v12_pending_outcome(_tx: &Transaction<'_>) -> rusqlite::Result<()> {
    Ok(())
}
