//! The `operation_agents` step on people's real history: from the version before with rows in
//! it, cut off halfway, on a second start, and opened by an older build.

use super::migrations::read_schema_version;
use super::*;
use crate::types::test_op_id;

/// The step's place in the ladder, found by what it adds, so a renumber leaves these cells alone.
fn step() -> usize {
    MIGRATIONS
        .iter()
        .position(|step| step.description.starts_with("operation_agents"))
        .expect("the step is in the ladder")
}

/// The version before the step.
fn before() -> u32 {
    MIGRATIONS[step()].version - 1
}

/// A journal from the version before, WAL as the app's: an outside client's create, a person's
/// copy, and the undo of that copy.
fn seed_history(path: &Path) -> Connection {
    seed_history_at(path, step())
}

/// [`seed_history`] in a journal that went through the first `steps` of the ladder.
fn seed_history_at(path: &Path, steps: usize) -> Connection {
    let conn = cmdr_fs::sqlite_util::open(path).expect("open");
    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;")
        .expect("pragmas");
    run_migrations(&conn, &MIGRATIONS[..steps]).expect("migrate to the older version");
    conn.execute_batch(
        "INSERT INTO dirs (dir_id, volume_id, parent_dir_id, name, name_folded) VALUES (1, 'root', NULL, '', '');
         INSERT INTO operations (op_id, kind, initiator, execution_status, rollback_state, started_at, ended_at)
             VALUES ('made', 'create_folder', 'ai_client', 'done', 'rollbackable', 1, 1),
                    ('copied', 'copy', 'user', 'done', 'rolled_back', 2, 2);
         INSERT INTO operations
             (op_id, kind, initiator, execution_status, rollback_state, rolls_back_op_id, started_at, ended_at)
             VALUES ('undone', 'delete', 'user', 'done', 'not_rollbackable', 'copied', 3, 3);
         INSERT INTO operation_items
             (op_id, seq, entry_type, row_role, source_dir_id, source_name, source_name_folded, size, outcome)
             VALUES ('made', 0, 'dir', 'rollback_unit', 1, 'New', 'new', NULL, 'done'),
                    ('copied', 0, 'file', 'rollback_unit', 1, 'a.txt', 'a.txt', 5, 'rolled_back');",
    )
    .expect("seed the history");
    conn
}

/// Every row of every table of `conn` as text, `meta` aside (it holds the version). An empty cell is
/// left out, so a column a later step adds shows only once a row claims something in it.
fn everything(conn: &Connection) -> Vec<String> {
    let tables: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name <> 'meta' ORDER BY name")
        .expect("tables")
        .query_map([], |row| row.get(0))
        .expect("tables")
        .collect::<Result<_, _>>()
        .expect("tables");
    let mut out = Vec::new();
    for table in tables {
        let mut stmt = conn
            .prepare(&format!("SELECT * FROM {table} ORDER BY 1, 2"))
            .expect("rows");
        let columns: Vec<String> = stmt.column_names().into_iter().map(str::to_string).collect();
        let mut rows = stmt.query([]).expect("rows");
        while let Some(row) = rows.next().expect("row") {
            let cells: Vec<String> = columns
                .iter()
                .enumerate()
                .map(|(n, column)| (column, row.get_ref(n).expect("cell")))
                .filter(|(_, cell)| *cell != rusqlite::types::ValueRef::Null)
                .map(|(column, cell)| format!("{column}={cell:?}"))
                .collect();
            out.push(format!("{table}: {}", cells.join("|")));
        }
    }
    out
}

fn schema(conn: &Connection) -> Vec<String> {
    conn.prepare("SELECT COALESCE(sql, name) FROM sqlite_master ORDER BY name")
        .expect("schema")
        .query_map([], |row| row.get(0))
        .expect("schema")
        .collect::<Result<_, _>>()
        .expect("schema")
}

fn agent() -> OperationAgent {
    OperationAgent {
        id: "00000000000000000000000000000001".into(),
        name: "test-agent".into(),
        verified: false,
        client_name: Some("Test client".into()),
    }
}

/// Copies `live` as a power cut would leave it: the main file and the WAL beside it.
fn copy_as_cut_off(live: &Path, to: &Path) {
    for suffix in ["", "-wal"] {
        let beside = |path: &Path| PathBuf::from(format!("{}{suffix}", path.display()));
        std::fs::copy(beside(live), beside(to)).expect("copy the files as they stand");
    }
}

#[test]
fn a_journal_from_the_version_before_keeps_every_row_and_claims_no_agent() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = operation_log_db_path(dir.path());
    let old = seed_history(&path);
    let history = everything(&old);
    drop(old);

    let store = OperationLogStore::open(&path, &|_| panic!("a good file is never set aside")).expect("open");

    let conn = store.conn();
    assert_eq!(
        everything(conn),
        history,
        "every row as it was, and no agent row made up"
    );
    let made = read_operation(conn, &test_op_id("made"))
        .expect("read")
        .expect("the create");
    assert_eq!(made.initiator, Initiator::AiClient);
    assert_eq!(made.agent, None, "nothing recorded its agent, so none is claimed");
    let copied = read_operation(conn, &test_op_id("copied"))
        .expect("read")
        .expect("the copy");
    assert_eq!(copied.inverse_op_id.as_deref(), Some("undone"));
}

/// A journal two versions behind (v9, what 0.65.0 left) takes every later step in one start: the
/// word on a half-done move back (v10) and the agents (v11) among them.
#[test]
fn a_journal_from_v9_takes_every_later_step_in_one_start() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = operation_log_db_path(dir.path());
    let old = seed_history_at(&path, 9);
    assert_eq!(read_schema_version(&old).expect("version"), 9);
    let operations = |conn: &Connection| {
        let mut rows = everything(conn);
        rows.retain(|row| !row.starts_with("operation_items"));
        rows
    };
    let history = operations(&old);
    drop(old);

    let store = OperationLogStore::open(&path, &|_| panic!("a good file is never set aside")).expect("open");

    let conn = store.conn();
    assert_eq!(
        read_schema_version(conn).expect("version"),
        MIGRATIONS.last().expect("ladder non-empty").version
    );
    assert_eq!(operations(conn), history);
    let (items, home): (u32, u32) = conn
        .query_row("SELECT COUNT(*), COUNT(came_home) FROM operation_items", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .expect("the v10 column is there");
    assert_eq!(
        (items, home),
        (2, 0),
        "every item is still there, and none claims it came home"
    );
    agents::insert(conn, &test_op_id("made"), &agent()).expect("the v11 table is there");
}

/// A history the version with the agents left (v11): the next start keeps every row and the agent
/// an operation is credited to, and the older app then refuses the file.
#[test]
fn a_journal_from_v11_keeps_its_agents_and_the_older_app_refuses_it_afterwards() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = operation_log_db_path(dir.path());
    let old = seed_history_at(&path, 11);
    agents::insert(&old, &test_op_id("made"), &agent()).expect("a credit");
    let history = everything(&old);
    drop(old);

    let store = OperationLogStore::open(&path, &|_| panic!("a good file is never set aside")).expect("open");

    let conn = store.conn();
    let newest = MIGRATIONS.last().expect("ladder non-empty").version;
    assert_eq!(read_schema_version(conn).expect("version"), newest);
    assert_eq!(everything(conn), history);
    let made = read_operation(conn, &test_op_id("made"))
        .expect("read")
        .expect("the create");
    assert_eq!(made.agent, Some(agent()));
    assert!(matches!(
        run_migrations(conn, &MIGRATIONS[..11]),
        Err(OperationLogStoreError::SchemaDowngrade { found, .. }) if found == newest
    ));
    assert_eq!(everything(conn), history, "refused, and untouched");
}

#[test]
fn a_second_start_changes_nothing() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = operation_log_db_path(dir.path());
    drop(seed_history(&path));
    let first = OperationLogStore::open(&path, &|_| None).expect("the first start");
    agents::insert(first.conn(), &test_op_id("made"), &agent()).expect("a credit");
    let (rows, tables) = (everything(first.conn()), schema(first.conn()));
    drop(first);

    let second = OperationLogStore::open(&path, &|_| None).expect("the second start");

    assert_eq!(everything(second.conn()), rows);
    assert_eq!(schema(second.conn()), tables);
    let made = read_operation(second.conn(), &test_op_id("made"))
        .expect("read")
        .expect("the create");
    assert_eq!(made.agent, Some(agent()));
}

#[test]
fn a_cut_off_in_the_middle_of_the_step_leaves_the_old_journal_and_the_next_start_finishes() {
    let dir = tempfile::tempdir().expect("temp dir");
    let live = operation_log_db_path(dir.path());
    let conn = seed_history(&live);
    let (history, tables) = (everything(&conn), schema(&conn));

    // The step ran and even reached the disk, but its commit never came. The spill makes the cut
    // land in the WAL rather than only in SQLite's own memory.
    conn.execute_batch("PRAGMA cache_size = 1; PRAGMA cache_spill = 1;")
        .expect("a cache that spills");
    let cut_dir = tempfile::tempdir().expect("temp dir");
    let cut = operation_log_db_path(cut_dir.path());
    let wal = PathBuf::from(format!("{}-wal", live.display()));
    let wal_before = std::fs::metadata(&wal).expect("the WAL").len();
    let tx = conn.unchecked_transaction().expect("begin");
    (MIGRATIONS[step()].up)(&tx).expect("run the step");
    tx.execute_batch(
        "CREATE TEMP TABLE n AS WITH RECURSIVE c(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM c WHERE i < 2000)
             SELECT i FROM c;
         INSERT INTO operations (op_id, kind, initiator, execution_status, rollback_state, started_at)
             SELECT 'bulk-' || i, 'copy', 'user', 'done', 'rollbackable', i FROM n;",
    )
    .expect("enough pages to spill");
    assert!(
        std::fs::metadata(&wal).expect("the WAL").len() > wal_before,
        "the cut has to land with some of the step on disk"
    );
    copy_as_cut_off(&live, &cut);
    drop(tx);

    let next = cmdr_fs::sqlite_util::open(&cut).expect("the next start opens it");
    assert_eq!(read_schema_version(&next).expect("version"), before());
    assert_eq!(schema(&next), tables, "half a step leaves nothing behind");
    assert_eq!(everything(&next), history);
    drop(next);

    let store = OperationLogStore::open(&cut, &|_| panic!("a cut-off file is a good file")).expect("finish the step");
    assert_eq!(everything(store.conn()), history, "the history is whole");
    agents::insert(store.conn(), &test_op_id("made"), &agent()).expect("the table is there");
}

/// Two processes that open the same old journal at once both end up with it: the one that comes
/// second finds the step done, where running it again would leave that process with no history.
#[test]
fn two_starts_at_once_both_get_the_whole_history() {
    const STARTS: usize = 4;
    let dir = tempfile::tempdir().expect("temp dir");
    let path = operation_log_db_path(dir.path());
    let history = everything(&seed_history(&path));
    let together = std::sync::Barrier::new(STARTS);

    std::thread::scope(|scope| {
        for _ in 0..STARTS {
            scope.spawn(|| {
                together.wait();
                let store =
                    OperationLogStore::open(&path, &|_| panic!("a good file is never set aside")).expect("open");
                assert_eq!(everything(store.conn()), history);
            });
        }
    });
}

#[test]
fn an_older_build_refuses_the_new_file_and_leaves_every_byte() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = operation_log_db_path(dir.path());
    let conn = seed_history(&path);
    run_migrations(&conn, MIGRATIONS).expect("migrate");
    agents::insert(&conn, &test_op_id("made"), &agent()).expect("a credit");
    let flush = || {
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .expect("checkpoint");
        std::fs::read(&path).expect("the file")
    };
    let bytes = flush();

    let refused = run_migrations(&conn, &MIGRATIONS[..step()]).expect_err("an older build refuses");

    assert!(
        matches!(refused, OperationLogStoreError::SchemaDowngrade { expected, .. } if expected == before()),
        "{refused:?}"
    );
    assert!(flush() == bytes, "the older build changes nothing in the file");
    run_migrations(&conn, MIGRATIONS).expect("the newer build opens it again");
    let made = read_operation(&conn, &test_op_id("made"))
        .expect("read")
        .expect("the create");
    assert_eq!(made.agent, Some(agent()), "the credit survives a downgrade and back");
}

/// A credit can't outlive its operation or name one that isn't there: the store itself holds it.
#[test]
fn a_credit_goes_with_its_operation_and_needs_one() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = OperationLogStore::open(&operation_log_db_path(dir.path()), &|_| None).expect("open");
    let conn = store.conn();
    assert!(
        agents::insert(conn, &test_op_id("nowhere"), &agent()).is_err(),
        "no operation, no credit"
    );
    conn.execute_batch(
        "INSERT INTO operations (op_id, kind, initiator, execution_status, rollback_state, started_at)
             VALUES ('op', 'copy', 'ai_client', 'done', 'rollbackable', 1);",
    )
    .expect("an operation");
    agents::insert(conn, &test_op_id("op"), &agent()).expect("credit");
    let someone_else = OperationAgent {
        id: "00000000000000000000000000000002".into(),
        ..agent()
    };
    agents::insert(conn, &test_op_id("op"), &someone_else).expect("a second credit is no fault");
    assert_eq!(
        agents::read(conn, &test_op_id("op")).expect("read"),
        Some(agent()),
        "the first stands"
    );

    conn.execute_batch("DELETE FROM operations WHERE op_id = 'op';")
        .expect("delete");

    assert_eq!(agents::read(conn, &test_op_id("op")).expect("read"), None);
}
