//! Store tests: the migration ladder (the risky, first-of-its-kind logic —
//! TDD'd with a real red), dir interning, and case folding. The full
//! open→write→read round-trip through the writer lives in `writer.rs` tests.

use cmdr_fs::app_path::PathFlavor;
use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::root_volume_id;
use rusqlite::Transaction;

use super::migrations::{HOLDS_AN_EDIT, migrate_to_current, read_schema_version};
use super::*;
use crate::types::test_op_id;

// ── Synthetic ladders, so the runner mechanism is tested independent of the
//    production schema. `widget` is a throwaway table these steps evolve. ──

fn v1_create_widget(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch("CREATE TABLE widget (id INTEGER PRIMARY KEY, a TEXT NOT NULL);")
}

fn v2_add_column(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch("ALTER TABLE widget ADD COLUMN b TEXT NOT NULL DEFAULT 'backfilled';")
}

const LADDER_V1: &[Migration] = &[Migration {
    version: 1,
    description: "create widget",
    up: v1_create_widget,
}];

const LADDER_V2: &[Migration] = &[
    Migration {
        version: 1,
        description: "create widget",
        up: v1_create_widget,
    },
    Migration {
        version: 2,
        description: "add widget.b",
        up: v2_add_column,
    },
];

/// A v1→v2 forward migration bumps the version stepwise AND preserves the rows
/// written under v1 (backfilling the new column). This is the whole point of a
/// migration ladder over delete-and-recreate: the user's data survives a schema
/// change.
#[test]
fn forward_migration_preserves_rows_and_bumps_version() {
    let conn = cmdr_fs::sqlite_util::open_in_memory().expect("in-memory db");

    // Bring the DB to v1 and write a row.
    run_migrations(&conn, LADDER_V1).expect("migrate to v1");
    assert_eq!(read_schema_version(&conn).expect("version"), 1, "v1 ladder ⇒ version 1");
    conn.execute("INSERT INTO widget (id, a) VALUES (1, 'hi')", [])
        .expect("insert v1 row");

    // Migrate forward to v2: the version bumps and the row survives with the
    // new column backfilled.
    run_migrations(&conn, LADDER_V2).expect("migrate to v2");
    assert_eq!(read_schema_version(&conn).expect("version"), 2, "v2 ladder ⇒ version 2");

    let (a, b): (String, String) = conn
        .query_row("SELECT a, b FROM widget WHERE id = 1", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .expect("row survived the migration");
    assert_eq!(a, "hi", "the pre-migration value is preserved");
    assert_eq!(b, "backfilled", "the new column is backfilled by the step");
}

/// Re-running the same ladder is a no-op: the version stays put and nothing is
/// re-applied (an idempotent open).
#[test]
fn re_running_the_ladder_is_a_noop() {
    let conn = cmdr_fs::sqlite_util::open_in_memory().expect("in-memory db");
    run_migrations(&conn, LADDER_V2).expect("migrate to v2");
    // A second identical run must not try to re-create the table (which would
    // error) or bump the version.
    run_migrations(&conn, LADDER_V2).expect("second run is a no-op");
    assert_eq!(read_schema_version(&conn).expect("version"), 2);
}

/// A stored version NEWER than the ladder (a downgrade: the user ran a newer
/// build, then an older one) is refused, never destroyed — the newer DB may hold
/// data this build can't represent.
#[test]
fn downgrade_is_refused_not_destroyed() {
    let conn = cmdr_fs::sqlite_util::open_in_memory().expect("in-memory db");
    run_migrations(&conn, LADDER_V2).expect("migrate to v2");
    conn.execute("INSERT INTO widget (id, a) VALUES (7, 'precious')", [])
        .expect("insert");

    // Opening the same DB with an OLDER ladder (max version 1 < stored 2) refuses.
    let err = run_migrations(&conn, LADDER_V1).expect_err("a downgrade must be refused");
    assert!(
        matches!(err, OperationLogStoreError::SchemaDowngrade { found: 2, expected: 1 }),
        "expected a typed SchemaDowngrade(found=2, expected=1), got {err:?}"
    );

    // The data is untouched — refuse means leave it alone.
    let a: String = conn
        .query_row("SELECT a FROM widget WHERE id = 7", [], |row| row.get(0))
        .expect("row still there");
    assert_eq!(a, "precious", "a refused downgrade must not destroy the DB");
}

/// A genuinely unparseable file (garbage bytes, not a SQLite DB) is handed to the
/// host's set-aside and recreated fresh — the ONLY case where recreating is
/// correct. The recreated DB is at the current schema version with the real
/// tables present. (What the app does with the file it's handed:
/// `operation_log_host`'s `an_unreadable_operation_log_is_kept_and_reported`.)
#[test]
fn unparseable_file_recreates_fresh() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = operation_log_db_path(dir.path());
    std::fs::write(&path, b"this is not a sqlite database at all").expect("write garbage");

    let kept = path.with_extension("db.kept");
    let handed = std::sync::Mutex::new(Vec::new());
    let set_aside = |unreadable: &Path| {
        handed
            .lock()
            .expect("no other holder panics")
            .push(unreadable.to_path_buf());
        std::fs::rename(unreadable, &kept).ok().map(|()| kept.clone())
    };
    let store = OperationLogStore::open(&path, &set_aside).expect("open recreates an unparseable file");
    assert_eq!(
        *handed.lock().expect("unpoisoned"),
        vec![path.clone()],
        "handed over once"
    );
    assert_eq!(
        std::fs::read(&kept).expect("read the copy"),
        b"this is not a sqlite database at all"
    );
    assert_eq!(
        store.schema_version().expect("version"),
        MIGRATIONS.last().expect("ladder non-empty").version,
        "the recreated DB is at the current schema version"
    );
    // The real schema exists: a read against `operations` succeeds and is empty.
    assert!(
        recent_operations(store.conn(), 10).expect("read works").is_empty(),
        "the recreated DB has the operations table and no rows"
    );
}

/// A row written before `rollback_skip_reason` existed reads as "reason not recorded",
/// never as a plausible-looking default. The step adds the column nullable with NO
/// backfill on purpose: those rollbacks ran without recording why they left an item
/// alone, so there is no honest value to invent for them.
#[test]
fn a_pre_migration_item_row_reads_as_no_recorded_skip_reason() {
    let conn = cmdr_fs::sqlite_util::open_in_memory().expect("in-memory db");
    // Bring the DB to v1 only — the production schema before the column existed.
    run_migrations(&conn, &MIGRATIONS[..1]).expect("migrate to v1");
    // Raw SQL, not `intern_dir`: that speaks the CURRENT dir identity, which a v1
    // schema doesn't have.
    conn.execute(
        "INSERT INTO dirs (dir_id, volume_id, parent_dir_id, name, name_folded) VALUES (1, 'vol-1', NULL, '', '')",
        [],
    )
    .expect("insert a v1 dir");
    let dir_id = 1_i64;
    conn.execute(
        "INSERT INTO operations (op_id, kind, initiator, execution_status, rollback_state, started_at)
         VALUES ('op', 'rename', 'user', 'done', 'partially_rolled_back', 1)",
        [],
    )
    .expect("insert a v1 operation");
    conn.execute(
        "INSERT INTO operation_items
            (op_id, seq, entry_type, row_role, source_dir_id, source_name, source_name_folded, outcome)
         VALUES ('op', 0, 'file', 'rollback_unit', ?1, 'a.txt', 'a.txt', 'skipped')",
        rusqlite::params![dir_id],
    )
    .expect("insert a v1 item");

    migrate_to_current(&conn).expect("migrate to the current version");

    let items = read_operation_items(&conn, &test_op_id("op"), 10).expect("read items");
    assert_eq!(items.len(), 1, "the pre-migration row survives the step");
    assert_eq!(items[0].outcome, ItemOutcome::Skipped, "its outcome is untouched");
    assert_eq!(
        items[0].rollback_skip_reason, None,
        "a skip recorded before the column existed reads as not recorded"
    );
}

/// A fresh `OperationLogStore::open` on a new path builds the full production
/// schema at the current version.
#[test]
fn fresh_open_builds_current_schema() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = operation_log_db_path(dir.path());
    let store = OperationLogStore::open(&path, &|_| None).expect("open fresh");
    assert_eq!(
        store.schema_version().expect("version"),
        MIGRATIONS.last().expect("ladder non-empty").version
    );
    assert!(recent_operations(store.conn(), 10).expect("read").is_empty());
}

// ── Interning ────────────────────────────────────────────────────────────────

/// Interning the same path twice returns the same id (dedup across operations —
/// a hot dir is stored once forever); sibling paths get distinct ids.
#[test]
fn intern_dir_dedups_and_distinguishes_siblings() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = operation_log_db_path(dir.path());
    let conn = open_write_connection(&path).expect("write conn");

    let first = intern_dir(&conn, &test_volume_id("vol-1"), "/Users/me/project").expect("intern");
    let again = intern_dir(&conn, &test_volume_id("vol-1"), "/Users/me/project").expect("intern again");
    assert_eq!(first, again, "the same path interns to the same id");

    let sibling = intern_dir(&conn, &test_volume_id("vol-1"), "/Users/me/other").expect("intern sibling");
    assert_ne!(first, sibling, "a sibling path gets a distinct id");

    // The parent chain is shared: /Users/me is interned once for both leaves.
    let parent = intern_dir(&conn, &test_volume_id("vol-1"), "/Users/me").expect("intern parent");
    assert_ne!(parent, first);
    assert_ne!(parent, sibling);

    // A different volume with the same path is a different dir.
    let other_vol = intern_dir(&conn, &test_volume_id("vol-2"), "/Users/me/project").expect("intern other vol");
    assert_ne!(first, other_vol, "same path on a different volume is a distinct dir");

    // The round-trips reconstruct back to the original paths.
    assert_eq!(reconstruct_dir_path(&conn, first).expect("path"), "/Users/me/project");
    assert_eq!(reconstruct_dir_path(&conn, parent).expect("path"), "/Users/me");
}

/// A file directly at the volume root interns to the root anchor (name ""), and
/// that root reconstructs to "/".
#[test]
fn intern_dir_handles_the_volume_root() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = operation_log_db_path(dir.path());
    let conn = open_write_connection(&path).expect("write conn");

    let root = intern_dir(&conn, &test_volume_id("vol-1"), "/").expect("intern root");
    let root_again = intern_dir(&conn, &test_volume_id("vol-1"), "").expect("intern empty");
    assert_eq!(root, root_again, "'/' and '' both resolve to the one root anchor");
    assert_eq!(reconstruct_dir_path(&conn, root).expect("path"), "/");
}

/// A remote volume's paths are rooted at `scheme://authority`, and that root has
/// to come back byte-for-byte: the rollback hands the rebuilt path to the volume.
/// Pre-fix the `//` was split away and `adb://serial/…` came back `/adb:/serial/…`.
#[test]
fn intern_dir_round_trips_a_scheme_rooted_path() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = operation_log_db_path(dir.path());
    let conn = open_write_connection(&path).expect("write conn");

    for remote in [
        "adb://TESTSERIAL0001/sdcard/Download",
        "sftp://test_user_1@testnas.local:22/home/test_user_1",
        "smb://nas/share",
        // A file directly at the remote root.
        "mtp://device",
    ] {
        let id = intern_dir(&conn, &test_volume_id("remote"), remote).expect("intern");
        assert_eq!(reconstruct_dir_path(&conn, id).expect("path"), remote);
        assert_eq!(join_leaf_text(remote, "a.zip"), format!("{remote}/a.zip"));
    }

    // The root is one shared row: two folders under it are siblings of each other.
    let download =
        intern_dir(&conn, &test_volume_id("remote"), "adb://TESTSERIAL0001/sdcard/Download").expect("intern");
    let dcim = intern_dir(&conn, &test_volume_id("remote"), "adb://TESTSERIAL0001/sdcard/DCIM").expect("intern");
    assert_ne!(download, dcim);

    // A local path is untouched by the scheme rule, colon or not.
    let local = intern_dir(&conn, &root_volume_id(), "/Users/me/a:b/c").expect("intern local");
    assert_eq!(reconstruct_dir_path(&conn, local).expect("path"), "/Users/me/a:b/c");
}

// ── Folding ──────────────────────────────────────────────────────────────────

/// `fold_name` lowercases (Unicode) and NFC-normalizes, so case variants and
/// decomposed/composed variants of one name fold to the same key.
#[test]
fn fold_name_folds_case_and_normalizes() {
    assert_eq!(fold_name("HeLLo.TXT"), "hello.txt");
    assert_eq!(fold_name("É"), fold_name("é"), "case folds");

    // A decomposed "e + combining acute" folds to the same key as composed "é".
    let decomposed = "Cafe\u{0301}"; // Cafe + U+0301
    let composed = "Café";
    assert_eq!(fold_name(decomposed), fold_name(composed), "NFC normalizes composition");
    assert_eq!(fold_name(composed), "café");
}

/// The interning identity is the EXACT name: case twins (and NFC/NFD twins) intern
/// to separate dir rows and each reconstructs to its own spelling. The log can't
/// know a volume's case rules, and on a case-sensitive one (SFTP to Linux, S3,
/// case-sensitive APFS) `/srv/Media` and `/srv/media` are different folders, so a
/// folded identity sent a rollback into the wrong twin (#527).
#[test]
fn intern_dir_keeps_case_and_normalization_twins_apart() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = operation_log_db_path(dir.path());
    let conn = open_write_connection(&path).expect("write conn");

    let upper = intern_dir(&conn, &test_volume_id("vol-1"), "/srv/Media").expect("intern upper");
    let lower = intern_dir(&conn, &test_volume_id("vol-1"), "/srv/media").expect("intern lower");
    assert_ne!(upper, lower, "case twins intern to separate dirs");
    assert_eq!(reconstruct_dir_path(&conn, upper).expect("path"), "/srv/Media");
    assert_eq!(reconstruct_dir_path(&conn, lower).expect("path"), "/srv/media");

    let composed = intern_dir(&conn, &test_volume_id("vol-1"), "/srv/Café").expect("intern NFC");
    let decomposed = intern_dir(&conn, &test_volume_id("vol-1"), "/srv/Cafe\u{0301}").expect("intern NFD");
    assert_ne!(composed, decomposed, "NFC and NFD spellings intern to separate dirs");

    assert_eq!(
        intern_dir(&conn, &test_volume_id("vol-1"), "/srv/media").expect("intern again"),
        lower,
        "the exact spelling still dedupes"
    );
}

/// The v3 step swaps the dir identity from the folded name to the exact one in
/// place. Rows a v2 DB already merged survive untouched (they can't be split: only
/// the first spelling was kept), and a NEW intern of the other spelling gets its own
/// row instead of reusing the merged one.
#[test]
fn v3_migration_keeps_merged_dirs_and_stops_merging_new_twins() {
    let conn = cmdr_fs::sqlite_util::open_in_memory().expect("in-memory db");
    run_migrations(&conn, &MIGRATIONS[..2]).expect("migrate to v2");
    // What a v2 build left behind: `/srv/Media` interned, folded identity.
    conn.execute_batch(
        "INSERT INTO dirs (dir_id, volume_id, parent_dir_id, name, name_folded) VALUES (1, 'vol-1', NULL, '', '');
         INSERT INTO dirs (dir_id, volume_id, parent_dir_id, name, name_folded) VALUES (2, 'vol-1', 1, 'srv', 'srv');
         INSERT INTO dirs (dir_id, volume_id, parent_dir_id, name, name_folded) VALUES (3, 'vol-1', 2, 'Media', 'media');",
    )
    .expect("seed v2 dirs");

    migrate_to_current(&conn).expect("migrate to current");

    assert_eq!(
        intern_dir(&conn, &test_volume_id("vol-1"), "/srv/Media").expect("intern"),
        3,
        "the old row survives"
    );
    let lower = intern_dir(&conn, &test_volume_id("vol-1"), "/srv/media").expect("intern lower");
    assert_ne!(lower, 3, "the other spelling no longer merges into it");
    assert_eq!(reconstruct_dir_path(&conn, lower).expect("path"), "/srv/media");
}

/// The v4 step adds the dest identity without inventing one: a row a v3 build wrote
/// survives whole and reads as "identity not recorded", which keeps its undo on the
/// older checks rather than refusing it.
#[test]
fn v4_migration_keeps_older_rows_with_no_recorded_identity() {
    let conn = cmdr_fs::sqlite_util::open_in_memory().expect("in-memory db");
    run_migrations(&conn, &MIGRATIONS[..3]).expect("migrate to v3");
    // What a v3 build left behind: a folder trashed from `/work` to `/.Trash`.
    conn.execute_batch(
        "INSERT INTO dirs (dir_id, volume_id, parent_dir_id, name, name_folded) VALUES (1, 'root', NULL, '', '');
         INSERT INTO dirs (dir_id, volume_id, parent_dir_id, name, name_folded) VALUES (2, 'root', 1, 'work', 'work');
         INSERT INTO dirs (dir_id, volume_id, parent_dir_id, name, name_folded) VALUES (3, 'root', 1, '.Trash', '.trash');
         INSERT INTO operations (op_id, kind, initiator, execution_status, rollback_state, started_at)
             VALUES ('op', 'trash', 'user', 'done', 'rollbackable', 1);
         INSERT INTO operation_items
             (op_id, seq, entry_type, row_role, source_dir_id, source_name, source_name_folded,
              dest_dir_id, dest_name, dest_name_folded, size, outcome)
             VALUES ('op', 0, 'dir', 'rollback_unit', 2, 'Invoices', 'invoices', 3, 'Invoices', 'invoices', 64, 'done');",
    )
    .expect("seed a v3 trash");

    migrate_to_current(&conn).expect("migrate to current");

    let units = read_typed_rollback_units(&conn, &test_op_id("op"), i64::MAX, 10).expect("units");
    assert_eq!(units.len(), 1, "the pre-migration row survives the step");
    assert_eq!(
        units[0].dest_path.as_ref().map(|p| p.as_str()),
        Some("/.Trash/Invoices")
    );
    assert_eq!(
        units[0].dest_identity, None,
        "no identity was recorded, so none is made up"
    );
}

/// The v7 step adds the attributes columns without inventing values: a row a v6 build wrote
/// survives whole and reads as "no attributes change".
#[test]
fn v7_migration_keeps_older_rows_with_no_attributes_change() {
    let conn = cmdr_fs::sqlite_util::open_in_memory().expect("in-memory db");
    run_migrations(&conn, &MIGRATIONS[..6]).expect("migrate to v6");
    // What a v6 build left behind: a rename of `/work/a.txt`.
    conn.execute_batch(
        "INSERT INTO dirs (dir_id, volume_id, parent_dir_id, name, name_folded) VALUES (1, 'root', NULL, '', '');
         INSERT INTO dirs (dir_id, volume_id, parent_dir_id, name, name_folded) VALUES (2, 'root', 1, 'work', 'work');
         INSERT INTO operations (op_id, kind, initiator, execution_status, rollback_state, started_at)
             VALUES ('op', 'rename', 'user', 'done', 'rollbackable', 1);
         INSERT INTO operation_items
             (op_id, seq, entry_type, row_role, source_dir_id, source_name, source_name_folded,
              dest_dir_id, dest_name, dest_name_folded, size, outcome)
             VALUES ('op', 0, 'file', 'rollback_unit', 2, 'a.txt', 'a.txt', 2, 'b.txt', 'b.txt', 5, 'done');",
    )
    .expect("seed a v6 rename");

    run_migrations(&conn, &MIGRATIONS[..7]).expect("migrate to v7");

    assert_eq!(read_schema_version(&conn).expect("version"), 7);
    // The reader selects every column a current row has.
    migrate_to_current(&conn).expect("migrate to current");
    let units = read_typed_rollback_units(&conn, &test_op_id("op"), i64::MAX, 10).expect("units");
    assert_eq!(units.len(), 1, "the pre-migration row survives the step");
    assert_eq!(units[0].source_path.as_str(), "/work/a.txt");
    assert_eq!(units[0].attributes, None, "no change was recorded, so none is made up");
}

/// The v8 step gives a compress somewhere to list what it packed, and an older one no
/// claim about it: its total reads as "never said", which keeps its archive.
#[test]
fn v8_migration_leaves_an_older_compress_with_no_claim_about_its_originals() {
    let conn = cmdr_fs::sqlite_util::open_in_memory().expect("in-memory db");
    run_migrations(&conn, &MIGRATIONS[..7]).expect("migrate to v7");
    conn.execute_batch(
        "INSERT INTO operations (op_id, kind, archive_subkind, initiator, execution_status, rollback_state, started_at,
                                 item_count)
             VALUES ('op', 'archive_edit', 'compress', 'user', 'done', 'rollbackable', 1, 3);",
    )
    .expect("seed a v7 compress");

    run_migrations(&conn, &MIGRATIONS[..8]).expect("migrate to v8");

    assert_eq!(read_schema_version(&conn).expect("version"), 8);
    migrate_to_current(&conn).expect("migrate to current");
    let op = read_operation(&conn, &test_op_id("op"))
        .expect("read")
        .expect("the row survives");
    assert_eq!(op.rollback_state, RollbackState::Rollbackable);
    assert_eq!(
        originals::read_originals_total(&conn, &test_op_id("op")).expect("read"),
        None
    );
    assert!(
        originals::read_originals_page(&conn, &test_op_id("op"), -1, 10)
            .expect("read")
            .is_empty()
    );
}

/// A crash halfway through the v8 step leaves a v7 journal with its history whole, which the
/// next launch migrates; and an app from before v8 refuses the newer file and leaves it as it
/// is, so what a compress packed survives a downgrade and back.
#[test]
fn v8_migration_survives_a_crash_halfway_and_an_older_app() {
    let dir = tempfile::tempdir().expect("temp dir");
    let live = operation_log_db_path(dir.path());
    let conn = cmdr_fs::sqlite_util::open(&live).expect("open");
    conn.execute_batch("PRAGMA journal_mode = WAL;").expect("wal");
    run_migrations(&conn, &MIGRATIONS[..7]).expect("migrate to v7");
    conn.execute_batch(
        "INSERT INTO operations (op_id, kind, archive_subkind, initiator, execution_status, rollback_state, started_at,
                                 item_count)
             VALUES ('op', 'archive_edit', 'compress', 'user', 'done', 'rollbackable', 1, 3);",
    )
    .expect("seed a v7 compress");

    // The disk as a crash finds it: the step ran, its commit never came.
    let crashed_dir = tempfile::tempdir().expect("temp dir");
    let crashed = operation_log_db_path(crashed_dir.path());
    let tx = conn.unchecked_transaction().expect("begin");
    (MIGRATIONS[7].up)(&tx).expect("run the step");
    for suffix in ["", "-wal"] {
        let beside = |path: &Path| PathBuf::from(format!("{}{suffix}", path.display()));
        std::fs::copy(beside(&live), beside(&crashed)).expect("copy the crash's files");
    }
    drop(tx);

    let conn = cmdr_fs::sqlite_util::open(&crashed).expect("the next launch opens it");
    assert_eq!(read_schema_version(&conn).expect("version"), 7);
    assert!(
        conn.prepare("SELECT originals_total FROM operations").is_err(),
        "half a step leaves nothing behind"
    );
    migrate_to_current(&conn).expect("migrate to current");
    assert!(
        read_operation(&conn, &test_op_id("op")).expect("read").is_some(),
        "the history is whole"
    );

    conn.execute_batch("UPDATE operations SET originals_total = 5 WHERE op_id = 'op';")
        .expect("a newer app records what it packed");
    let refused = run_migrations(&conn, &MIGRATIONS[..7]).expect_err("an older app refuses the newer file");
    assert!(
        matches!(refused, OperationLogStoreError::SchemaDowngrade { expected: 7, .. }),
        "{refused:?}"
    );
    migrate_to_current(&conn).expect("the newer app opens it again");
    assert_eq!(
        originals::read_originals_total(&conn, &test_op_id("op")).expect("read"),
        Some(5)
    );
}

/// A v8 journal holding a finished copy of `/work/a.txt` to `/backup/a.txt`, `mtime` 7.
fn seed_a_v8_copy(conn: &Connection) {
    run_migrations(conn, &MIGRATIONS[..8]).expect("migrate to v8");
    conn.execute_batch(
        "INSERT INTO dirs (dir_id, volume_id, parent_dir_id, name, name_folded) VALUES (1, 'root', NULL, '', '');
         INSERT INTO dirs (dir_id, volume_id, parent_dir_id, name, name_folded) VALUES (2, 'root', 1, 'work', 'work');
         INSERT INTO dirs (dir_id, volume_id, parent_dir_id, name, name_folded)
             VALUES (3, 'root', 1, 'backup', 'backup');
         INSERT INTO operations (op_id, kind, initiator, execution_status, rollback_state, started_at)
             VALUES ('op', 'copy', 'user', 'done', 'rollbackable', 1);
         INSERT INTO operation_items
             (op_id, seq, entry_type, row_role, source_dir_id, source_name, source_name_folded,
              dest_dir_id, dest_name, dest_name_folded, size, mtime, outcome)
             VALUES ('op', 0, 'file', 'rollback_unit', 2, 'a.txt', 'a.txt', 3, 'a.txt', 'a.txt', 5, 7, 'done');",
    )
    .expect("seed a v8 copy");
}

/// The v9 step adds the original's own date without inventing one: a row a v8 build wrote
/// survives whole and says nothing of it.
#[test]
fn v9_migration_keeps_older_rows_with_no_date_for_the_original() {
    let conn = cmdr_fs::sqlite_util::open_in_memory().expect("in-memory db");
    seed_a_v8_copy(&conn);

    run_migrations(&conn, &MIGRATIONS[..9]).expect("migrate to v9");

    assert_eq!(read_schema_version(&conn).expect("version"), 9);
    migrate_to_current(&conn).expect("migrate to current");
    let units = read_typed_rollback_units(&conn, &test_op_id("op"), i64::MAX, 10).expect("units");
    assert_eq!(units.len(), 1, "the pre-migration row survives the step");
    assert_eq!(units[0].source_path.as_str(), "/work/a.txt");
    assert_eq!((units[0].size, units[0].mtime), (Some(5), Some(7)));
    assert_eq!(units[0].source_mtime, None, "no date was recorded, so none is made up");
}

/// A crash halfway through the v9 step leaves a v8 journal with its history whole, which the
/// next launch migrates; and an app from before v9 refuses the newer file and leaves it as it
/// is, byte for byte, so an original's date survives a downgrade and back.
#[test]
fn v9_migration_survives_a_crash_halfway_and_an_older_app() {
    let dir = tempfile::tempdir().expect("temp dir");
    let live = operation_log_db_path(dir.path());
    let conn = cmdr_fs::sqlite_util::open(&live).expect("open");
    conn.execute_batch("PRAGMA journal_mode = WAL;").expect("wal");
    seed_a_v8_copy(&conn);

    // The disk as a crash finds it: the step ran, its commit never came.
    let crashed_dir = tempfile::tempdir().expect("temp dir");
    let crashed = operation_log_db_path(crashed_dir.path());
    let tx = conn.unchecked_transaction().expect("begin");
    (MIGRATIONS[8].up)(&tx).expect("run the step");
    for suffix in ["", "-wal"] {
        let beside = |path: &Path| PathBuf::from(format!("{}{suffix}", path.display()));
        std::fs::copy(beside(&live), beside(&crashed)).expect("copy the crash's files");
    }
    drop(tx);

    let conn = cmdr_fs::sqlite_util::open(&crashed).expect("the next launch opens it");
    assert_eq!(read_schema_version(&conn).expect("version"), 8);
    assert!(
        conn.prepare("SELECT source_mtime FROM operation_items").is_err(),
        "half a step leaves nothing behind"
    );
    migrate_to_current(&conn).expect("migrate to current");
    conn.execute_batch("UPDATE operation_items SET source_mtime = 6 WHERE op_id = 'op';")
        .expect("a newer app records the original's date");
    // Everything into the main file, so its bytes are the whole journal.
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .expect("checkpoint");
    let before = std::fs::read(&crashed).expect("the newer file");

    let refused = run_migrations(&conn, &MIGRATIONS[..8]).expect_err("an older app refuses the newer file");

    assert!(
        matches!(refused, OperationLogStoreError::SchemaDowngrade { expected: 8, .. }),
        "{refused:?}"
    );
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .expect("checkpoint");
    assert!(
        std::fs::read(&crashed).expect("the refused file") == before,
        "the older app changes nothing in the file"
    );
    migrate_to_current(&conn).expect("the newer app opens it again");
    let units = read_typed_rollback_units(&conn, &test_op_id("op"), i64::MAX, 10).expect("units");
    assert_eq!((units[0].mtime, units[0].source_mtime), (Some(7), Some(6)));
}

/// The v10 step records nothing for a row an older build held back, so its undo is what it
/// always was; and an older app refuses the newer file.
#[test]
fn v10_migration_leaves_older_rows_with_no_word_of_a_file_that_came_home() {
    let conn = cmdr_fs::sqlite_util::open_in_memory().expect("in-memory db");
    seed_a_v8_copy(&conn);
    run_migrations(&conn, &MIGRATIONS[..9]).expect("migrate to v9");
    conn.execute_batch("UPDATE operation_items SET outcome = 'skipped', rollback_skip_reason = 'in_use';")
        .expect("an older build's undo met a holder");

    run_migrations(&conn, &MIGRATIONS[..10]).expect("migrate to v10");

    assert_eq!(read_schema_version(&conn).expect("version"), 10);
    let units = read_typed_rollback_units(&conn, &test_op_id("op"), i64::MAX, 10).expect("units");
    assert_eq!(units.len(), 1, "it still awaits its undo");
    assert_eq!(
        (units[0].rollback_skip_reason, units[0].came_home),
        (Some(SkipReason::InUse), None)
    );
    // Text nothing here writes proves nothing either.
    conn.execute_batch("UPDATE operation_items SET came_home = '{\"home\":true}';")
        .expect("damage");
    let units = read_typed_rollback_units(&conn, &test_op_id("op"), i64::MAX, 10).expect("units");
    assert_eq!(units[0].came_home, None);
    assert!(matches!(
        run_migrations(&conn, &MIGRATIONS[..9]),
        Err(OperationLogStoreError::SchemaDowngrade { expected: 9, .. })
    ));
}

/// The step that lets a row wait for its write changes no older row, and an older build refuses the
/// file from there on, with every row left as it was.
#[test]
fn the_pending_outcome_leaves_older_rows_alone_and_an_older_build_refuses_the_file() {
    let step = MIGRATIONS
        .iter()
        .position(|step| step.description.contains("pending"))
        .expect("the step is on the ladder");
    let (older, up_to_it) = (&MIGRATIONS[..step], &MIGRATIONS[..=step]);
    let conn = cmdr_fs::sqlite_util::open_in_memory().expect("in-memory db");
    seed_a_v8_copy(&conn);
    run_migrations(&conn, older).expect("migrate to the version before");
    let before = read_operation_items(&conn, &test_op_id("op"), 10).expect("rows");

    run_migrations(&conn, up_to_it).expect("the step");

    let version = MIGRATIONS[step].version;
    assert_eq!(read_schema_version(&conn).expect("version"), version);
    assert!(!before.is_empty());
    assert_eq!(
        read_operation_items(&conn, &test_op_id("op"), 10).expect("rows"),
        before
    );

    conn.execute_batch("UPDATE operation_items SET outcome = 'pending';")
        .expect("this build waits on a write");
    assert!(matches!(
        run_migrations(&conn, older),
        Err(OperationLogStoreError::SchemaDowngrade { found, .. }) if found == version
    ));
    assert_eq!(
        read_schema_version(&conn).expect("version"),
        version,
        "refused, and untouched"
    );
    let after = read_operation_items(&conn, &test_op_id("op"), 10).expect("rows");
    assert_eq!(after.len(), before.len());
    assert!(after.iter().all(|row| row.outcome == ItemOutcome::Pending));
}

/// A quit in the middle of the pending step leaves the version before it, which the next launch
/// migrates; and an older app that opens the newer file leaves every
/// byte of it as it is, a write in doubt included.
#[test]
fn the_pending_step_survives_a_crash_halfway_and_an_older_app() {
    let step = MIGRATIONS
        .iter()
        .position(|step| step.description.contains("pending"))
        .expect("the step is on the ladder");
    let (older, version) = (&MIGRATIONS[..step], MIGRATIONS[step].version);
    let dir = tempfile::tempdir().expect("temp dir");
    let live = operation_log_db_path(dir.path());
    let conn = cmdr_fs::sqlite_util::open(&live).expect("open");
    conn.execute_batch("PRAGMA journal_mode = WAL;").expect("wal");
    seed_a_v8_copy(&conn);
    run_migrations(&conn, older).expect("migrate to the version before");

    // The disk as a crash finds it: the step ran and stamped its version, its commit never came.
    let crashed_dir = tempfile::tempdir().expect("temp dir");
    let crashed = operation_log_db_path(crashed_dir.path());
    let tx = conn.unchecked_transaction().expect("begin");
    (MIGRATIONS[step].up)(&tx).expect("run the step");
    tx.execute(
        "UPDATE meta SET value = ?1 WHERE key = 'schema_version'",
        [version.to_string()],
    )
    .expect("stamp");
    for suffix in ["", "-wal"] {
        let beside = |path: &Path| PathBuf::from(format!("{}{suffix}", path.display()));
        std::fs::copy(beside(&live), beside(&crashed)).expect("copy the crash's files");
    }
    drop(tx);

    let conn = cmdr_fs::sqlite_util::open(&crashed).expect("the next launch opens it");
    assert_eq!(
        read_schema_version(&conn).expect("version"),
        MIGRATIONS[step - 1].version
    );
    run_migrations(&conn, &MIGRATIONS[..=step]).expect("migrate again");
    conn.execute_batch("UPDATE operation_items SET outcome = 'pending';")
        .expect("a newer app records a write ahead");
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .expect("checkpoint");
    let before = std::fs::read(&crashed).expect("the newer file");

    assert!(matches!(
        run_migrations(&conn, older),
        Err(OperationLogStoreError::SchemaDowngrade { found, .. }) if found == version
    ));

    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .expect("checkpoint");
    assert!(
        std::fs::read(&crashed).expect("the refused file") == before,
        "the older app changes nothing in the file"
    );
    migrate_to_current(&conn).expect("the newer app opens it again");
    let units = read_typed_rollback_units(&conn, &test_op_id("op"), i64::MAX, 10).expect("units");
    assert_eq!(units[0].outcome, ItemOutcome::Pending, "still there for the undo");
}

/// The startup reconcile's two reads never scan a table: the original's rows come off
/// `operation_items_op_seq` (by `op_id`), and its inverses off `operations_rolls_back`
/// then each inverse's rows off the same item index. A bare `SCAN operation_items`
/// here would read every journaled row of every op at launch.
#[test]
fn the_reconcile_reads_are_index_served() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = OperationLogStore::open(&operation_log_db_path(dir.path()), &|_| None).expect("open");
    for sql in [HAS_ROLLBACK_OUTCOME_SQL, ANY_INVERSE_REVERSED_SQL] {
        let mut stmt = store
            .conn()
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .expect("explain");
        let plan: Vec<String> = stmt
            .query_map(rusqlite::params!["op", "x"], |row| row.get::<_, String>(3))
            .expect("plan")
            .collect::<Result<_, _>>()
            .expect("rows");
        for step in &plan {
            assert!(
                !(step.starts_with("SCAN operation") && !step.contains("USING")),
                "a full table scan in {sql}: {plan:?}"
            );
        }
        assert!(
            plan.iter().any(|s| s.contains("operation_items_op_seq")),
            "the item rows come off the (op_id, seq) index in {sql}: {plan:?}"
        );
    }
}

/// Read-only connections open with the smaller page cache, write connections
/// with the bigger one. Both are upper bounds drawn from the process-wide slab;
/// budgets and rationale: `cmdr_fs::sqlite_util`.
#[test]
fn read_connections_get_a_smaller_page_cache_than_write_connections() {
    use cmdr_fs::sqlite_util::{READ_PAGE_CACHE_KIB, WRITE_PAGE_CACHE_KIB, page_cache_kib};

    let dir = tempfile::tempdir().expect("temp dir");
    let path = operation_log_db_path(dir.path());
    let write = open_write_connection(&path).expect("write conn");
    let read = open_read_connection(&path).expect("read conn");

    assert_eq!(page_cache_kib(&write), WRITE_PAGE_CACHE_KIB);
    assert_eq!(page_cache_kib(&read), READ_PAGE_CACHE_KIB);
}

// ── The stored path forms ────────────────────────────────────────────────────

/// Every dir path the writers store reads back byte for byte: names with a space,
/// a `\`, a `:`, a leading dot, NFD, and a pick segment, local and scheme-rooted.
/// The app-path type keeps every one of these spellings, so no row changes.
#[test]
fn a_stored_dir_reads_back_byte_for_byte() {
    let dir = tempfile::tempdir().expect("temp dir");
    let conn = open_write_connection(&operation_log_db_path(dir.path())).expect("write conn");

    for path in [
        "/Users/test_user_1/a b/c-d",
        "/srv/a\\b/c:d",
        "/Users/test_user_1/.config",
        "/Users/test_user_1/cafe\u{0301}",
        "/DCIM/\u{0}4242",
        "sftp://test_user_1@testnas.local:22/srv/data",
        "s3://bucket/a b",
        "nfs://testnas.local/%2Fexport/x",
        "mtp://device/65537/DCIM",
    ] {
        let id = intern_dir(&conn, &test_volume_id("vol"), path).expect("intern");
        assert_eq!(reconstruct_dir_path(&conn, id).expect("path"), path);
    }
}

/// Interning splits on `/` and drops empty names, so a trailing `/` and a doubled
/// `/` never reach a row: each is the same dir as its plain spelling and reads back
/// as it. A `.` and a `..` are NOT resolved: they're stored as names. This is the
/// normalized form the app-path type writes, so the type changes no row.
#[test]
fn a_trailing_or_doubled_slash_never_reaches_a_row_and_dots_are_names() {
    let dir = tempfile::tempdir().expect("temp dir");
    let conn = open_write_connection(&operation_log_db_path(dir.path())).expect("write conn");

    let plain = intern_dir(&conn, &test_volume_id("vol"), "/a/b").expect("intern");
    for spelling in ["/a/b/", "/a//b", "/a/b//"] {
        assert_eq!(
            intern_dir(&conn, &test_volume_id("vol"), spelling).expect("intern"),
            plain,
            "{spelling}"
        );
    }
    // A leading `//` is the `/` root on macOS and Linux; on Windows it's a UNC share
    // (`a_drive_or_unc_path_is_one_root_name_on_windows`).
    assert_eq!(
        intern_dir_as(&conn, &test_volume_id("vol"), "//a/b", PathFlavor::Posix).expect("intern"),
        plain
    );
    assert_eq!(reconstruct_dir_path(&conn, plain).expect("path"), "/a/b");

    let remote = intern_dir(&conn, &test_volume_id("vol"), "sftp://h:22/srv").expect("intern");
    assert_eq!(
        intern_dir(&conn, &test_volume_id("vol"), "sftp://h:22/srv/").expect("intern"),
        remote
    );
    assert_eq!(reconstruct_dir_path(&conn, remote).expect("path"), "sftp://h:22/srv");

    let dotted = intern_dir(&conn, &test_volume_id("vol"), "/a/./b/../c").expect("intern");
    assert_ne!(dotted, plain);
    assert_eq!(reconstruct_dir_path(&conn, dotted).expect("path"), "/a/./b/../c");
}

/// On Windows a drive (`C:/`) and a UNC share (`//srv/share/`) are each ONE name in the
/// chain, like a scheme root, so a rollback hands the volume the path the operation
/// acted on. Split on `/` like the rest, `C:/x/y` came back as `/C:/x/y` and
/// `//srv/share/x` as `/srv/share/x`, paths no Windows volume holds. Pure SQL, so it runs
/// on every OS through the Windows rules.
#[test]
fn a_drive_or_unc_path_is_one_root_name_on_windows() {
    let dir = tempfile::tempdir().expect("temp dir");
    let conn = open_write_connection(&operation_log_db_path(dir.path())).expect("write conn");
    let intern = |path: &str| intern_dir_as(&conn, &test_volume_id("vol"), path, PathFlavor::Windows).expect("intern");
    let find = |path: &str| find_dir_as(&conn, &test_volume_id("vol"), path, PathFlavor::Windows).expect("find");
    let path_of = |id: i64| reconstruct_dir_path(&conn, id).expect("path");

    for path in ["C:/x/y", "C:/", "//srv/share/x", "//srv/share/", "sftp://h:22/srv"] {
        let id = intern(path);
        assert_eq!(path_of(id), path);
        assert_eq!(find(path), Some(id), "{path}");
    }
    // The leaf joins under the root without a second `/`, and with `/` alone.
    assert_eq!(join_leaf_text("C:/", "a.txt"), "C:/a.txt");
    assert_eq!(join_leaf_text("C:/x", "a.txt"), "C:/x/a.txt");
    assert_eq!(join_leaf_text("//srv/share/", "a.txt"), "//srv/share/a.txt");

    // The spellings of one root share its row: the drive letter in canonical case, a
    // trailing `/` dropped, and a one-letter scheme read as the drive it is.
    let x = intern("C:/x");
    for spelling in ["c:/x", "C:/x/", "C://x", "C:"] {
        let expected = if spelling == "C:" { intern("C:/") } else { x };
        assert_eq!(intern(spelling), expected, "{spelling}");
    }
    // The root is one row: two folders under it are siblings of each other, and two
    // shares on one server are two roots.
    assert_eq!(
        path_of(intern("//srv/other/x")),
        "//srv/other/x",
        "a second share is its own root"
    );
    assert_ne!(intern("//srv/share/x"), intern("//srv/other/x"));

    // A POSIX-kind path on a Windows host keeps the `/` root, and a folder NAMED `C:`
    // under it is a name, never the drive: two rows, two paths.
    let named = intern("/C:/x");
    assert_eq!(path_of(named), "/C:/x");
    assert_ne!(named, x);
    // A `//` head missing its share isn't a UNC root: it splits as before.
    assert_eq!(path_of(intern("//srv")), "/srv");
}

/// On macOS and Linux neither Windows shape is a root, so their rows keep the bytes
/// they always had (`C:/x/y` is relative text there, `//srv` the `/` root).
#[test]
fn a_drive_or_unc_path_keeps_the_posix_root_on_macos_and_linux() {
    let dir = tempfile::tempdir().expect("temp dir");
    let conn = open_write_connection(&operation_log_db_path(dir.path())).expect("write conn");

    let drive = intern_dir_as(&conn, &test_volume_id("vol"), "C:/x/y", PathFlavor::Posix).expect("intern");
    assert_eq!(reconstruct_dir_path(&conn, drive).expect("path"), "/C:/x/y");
    let unc = intern_dir_as(&conn, &test_volume_id("vol"), "//srv/share/x", PathFlavor::Posix).expect("intern");
    assert_eq!(reconstruct_dir_path(&conn, unc).expect("path"), "/srv/share/x");
}

/// 0.66.0 is on schema v12 and refuses anything newer, so what's kept beside the ladder must not take a
/// number of its own: going back to 0.66 keeps the history (#2549, #2528).
#[test]
fn the_columns_outside_the_ladder_take_no_schema_version_so_an_older_version_still_opens_the_log() {
    let conn = cmdr_fs::sqlite_util::open_in_memory().expect("in-memory db");
    run_migrations(&conn, MIGRATIONS).expect("the ladder alone");
    for column in [
        "items_skipped",
        "ways",
        "originals_kept",
        "job",
        "job_run",
        "stopped_on_purpose",
    ] {
        conn.prepare(&format!("SELECT {column} FROM operations"))
            .expect_err("no step of the ladder adds the column");
    }
    migrate_to_current(&conn).expect("migrate to current");

    conn.prepare("SELECT items_skipped, ways, originals_kept, job, job_run, stopped_on_purpose FROM operations")
        .expect("the columns are there");
    let version = read_schema_version(&conn).expect("version");
    assert_eq!(version, MIGRATIONS.last().expect("ladder non-empty").version);
    run_migrations(&conn, &MIGRATIONS[..12]).expect("0.66.0's own ladder accepts the file");
}

/// The number that says a journal holds an edit is no step: a later one skips it, and a journal with or
/// without an edit takes that step alike (#2577).
#[test]
fn no_step_of_the_ladder_takes_the_number_of_a_journal_with_an_edit() {
    assert!(MIGRATIONS.iter().all(|step| step.version != HOLDS_AN_EDIT));
    for holds_an_edit in [false, true] {
        let conn = cmdr_fs::sqlite_util::open_in_memory().expect("in-memory db");
        migrate_to_current(&conn).expect("migrate");
        if holds_an_edit {
            stamp_holds_an_edit(&conn).expect("stamp");
        }
        migrate_to_current(&conn).expect("this build opens it again");
        let next = [Migration {
            version: HOLDS_AN_EDIT + 1,
            description: "a later one",
            up: |tx| tx.execute_batch("CREATE TABLE later (id INTEGER);"),
        }];
        run_migrations(&conn, &next).expect("and so does a later one");
        stamp_holds_an_edit(&conn).expect("stamp");
        assert_eq!(read_schema_version(&conn).expect("version"), HOLDS_AN_EDIT + 1);
    }
}

/// An older row counted its skipped items too, and nothing in it says how many: it keeps its count and
/// makes no claim. So does one that 0.66 writes after the column is there (#2549).
#[test]
fn a_row_from_an_older_version_keeps_its_count_and_never_guesses_what_was_skipped() {
    let conn = cmdr_fs::sqlite_util::open_in_memory().expect("in-memory db");
    run_migrations(&conn, &MIGRATIONS[..12]).expect("migrate to v12");
    let older_writes = |op_id: &str| {
        conn.execute(
            "INSERT INTO operations (op_id, kind, initiator, execution_status, rollback_state, started_at,
                                     item_count, items_done)
                 VALUES (?1, 'copy', 'user', 'done', 'rollbackable', 1, 6, 6)",
            [op_id],
        )
        .expect("a copy by an older version");
    };
    older_writes("before");
    migrate_to_current(&conn).expect("the newer version opens it");
    older_writes("after-going-back");
    migrate_to_current(&conn).expect("a second open changes nothing");

    for op_id in ["before", "after-going-back"] {
        let op = read_operation(&conn, &test_op_id(op_id))
            .expect("read")
            .expect("the row is there");
        assert_eq!(
            (op.item_count, op.items_done, op.items_skipped, op.originals_kept),
            (6, 6, None, 0),
            "{op_id}"
        );
    }
}
