//! Store lifecycle tests: the migration ladder (the risky, template-mirrored logic), the
//! open→recreate/refuse behavior, consent, and the token round-trips. The conversation / message /
//! FTS / cost query round-trips live in `crates/cmdr-agent/src/store/`.

use rusqlite::Transaction;

use super::migrations::read_schema_version;
use super::testing::assert_token_round_trip;
use super::types::ConversationOrigin;
use super::*;

// ── Synthetic ladders, so the runner mechanism is tested independent of the production
//    schema. `widget` is a throwaway table these steps evolve. ──

fn v1_create_widget(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch("CREATE TABLE widget (id INTEGER PRIMARY KEY, a TEXT NOT NULL);")
}

fn v2_add_column(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch("ALTER TABLE widget ADD COLUMN b TEXT NOT NULL DEFAULT 'backfilled';")
}

/// The host's half of [`AgentStore::open`], for a file that reads.
fn never_unreadable(path: &Path) -> Option<PathBuf> {
    panic!("{} reads, so nothing sets it aside", path.display())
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

/// A v1→v2 forward migration bumps the version stepwise AND preserves the rows written
/// under v1 (backfilling the new column) — the whole point of a ladder over
/// delete-and-recreate: the user's chat history survives a schema change.
#[test]
fn forward_migration_preserves_rows_and_bumps_version() {
    let conn = cmdr_fs::sqlite_util::open_in_memory().expect("in-memory db");
    run_migrations(&conn, LADDER_V1).expect("migrate to v1");
    assert_eq!(read_schema_version(&conn).expect("version"), 1);
    conn.execute("INSERT INTO widget (id, a) VALUES (1, 'hi')", [])
        .expect("insert v1 row");

    run_migrations(&conn, LADDER_V2).expect("migrate to v2");
    assert_eq!(read_schema_version(&conn).expect("version"), 2);

    let (a, b): (String, String) = conn
        .query_row("SELECT a, b FROM widget WHERE id = 1", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .expect("row survived the migration");
    assert_eq!(a, "hi", "the pre-migration value is preserved");
    assert_eq!(b, "backfilled", "the new column is backfilled by the step");
}

/// Re-running the same ladder is a no-op: the version stays put and nothing re-applies.
#[test]
fn re_running_the_ladder_is_a_noop() {
    let conn = cmdr_fs::sqlite_util::open_in_memory().expect("in-memory db");
    run_migrations(&conn, LADDER_V2).expect("migrate to v2");
    run_migrations(&conn, LADDER_V2).expect("second run is a no-op");
    assert_eq!(read_schema_version(&conn).expect("version"), 2);
}

/// A stored version NEWER than the ladder (a downgrade) is refused, never destroyed — the
/// newer DB may hold data this build can't represent.
#[test]
fn downgrade_is_refused_not_destroyed() {
    let conn = cmdr_fs::sqlite_util::open_in_memory().expect("in-memory db");
    run_migrations(&conn, LADDER_V2).expect("migrate to v2");
    conn.execute("INSERT INTO widget (id, a) VALUES (7, 'precious')", [])
        .expect("insert");

    let err = run_migrations(&conn, LADDER_V1).expect_err("a downgrade must be refused");
    assert!(
        matches!(err, AgentStoreError::SchemaDowngrade { found: 2, expected: 1 }),
        "expected a typed SchemaDowngrade(found=2, expected=1), got {err:?}"
    );

    let a: String = conn
        .query_row("SELECT a FROM widget WHERE id = 7", [], |row| row.get(0))
        .expect("row still there");
    assert_eq!(a, "precious", "a refused downgrade must not destroy the DB");
}

/// A genuinely unparseable file (garbage bytes) is set aside and recreated fresh through
/// `AgentStore::open` — the ONLY case where recreating is correct. The recreated
/// DB is at the current schema version with the real tables present.
#[test]
fn unparseable_file_recreates_fresh() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = main_db_path(dir.path());
    std::fs::write(&path, b"this is not a sqlite database at all").expect("write garbage");

    let aside = dir.path().join("kept");
    let store = AgentStore::open(&path, |unreadable| {
        std::fs::rename(unreadable, &aside).expect("the host moves it");
        Some(aside.clone())
    })
    .expect("open recreates an unparseable file");
    assert_eq!(
        std::fs::read(&aside).expect("read the copy"),
        b"this is not a sqlite database at all",
        "the host got the unreadable file itself"
    );
    assert_eq!(
        store.schema_version().expect("version"),
        MIGRATIONS.last().expect("ladder non-empty").version,
        "the recreated DB is at the current schema version"
    );
    let origins: Vec<Option<String>> = store
        .conn()
        .prepare("SELECT origin FROM conversations ORDER BY id")
        .and_then(|mut stmt| stmt.query_map([], |row| row.get(0))?.collect())
        .expect("the conversations table exists and reads");
    assert_eq!(
        origins,
        ConversationOrigin::LEDGERS.map(|ledger| Some(ledger.as_token().to_string())),
        "the recreated DB has the real schema and only the reserved cost-ledger rows, which nothing lists"
    );
}

/// A host that couldn't move the file leaves it where it was, and the app still gets a database.
#[test]
fn an_unparseable_file_nobody_could_move_is_replaced() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = main_db_path(dir.path());
    std::fs::write(&path, b"this is not a sqlite database at all").expect("write garbage");

    let store = AgentStore::open(&path, |_| None).expect("open recreates it all the same");
    assert_eq!(
        store.schema_version().expect("version"),
        MIGRATIONS.last().expect("ladder non-empty").version
    );
}

/// A fresh `AgentStore::open` on a new path builds the full production schema at the
/// current version, including the FTS5 virtual table.
#[test]
fn fresh_open_builds_current_schema() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = main_db_path(dir.path());
    let store = AgentStore::open(&path, never_unreadable).expect("open fresh");
    assert_eq!(
        store.schema_version().expect("version"),
        MIGRATIONS.last().expect("ladder non-empty").version
    );
    // The FTS5 virtual table is queryable — a MATCH against the empty index returns no
    // rows rather than erroring, proving the `fts5` feature is compiled in.
    let hits: i64 = store
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM messages_fts WHERE messages_fts MATCH 'anything'",
            [],
            |row| row.get(0),
        )
        .expect("messages_fts is a live FTS5 table");
    assert_eq!(hits, 0);
}

/// A v1 database (the shipped initial schema) with an existing conversation migrates
/// forward to the current version, gaining `last_model` as NULL without touching rows.
#[test]
fn production_v1_db_migrates_forward_gaining_last_model() {
    let conn = cmdr_fs::sqlite_util::open_in_memory().expect("in-memory db");
    run_migrations(&conn, &MIGRATIONS[..1]).expect("run v1 only");
    conn.execute(
        "INSERT INTO conversations (id, title, created_at, updated_at) VALUES (1, 'old thread', 10, 10)",
        [],
    )
    .expect("insert v1 row");

    run_migrations(&conn, MIGRATIONS).expect("migrate to current");

    let last_model: Option<String> = conn
        .query_row("SELECT last_model FROM conversations WHERE id = 1", [], |row| {
            row.get(0)
        })
        .expect("last_model column exists after the migration");
    assert_eq!(last_model, None, "pre-existing rows read as no recorded model");
}

/// A v11 database's groups gain `source_folder` once, from their stored paths: one folder for a
/// group that has one, NULL for a group that spans folders, so the review names the right folder
/// without streaming paths on every refresh.
#[test]
fn a_v11_db_backfills_each_groups_shared_source_folder() {
    let conn = cmdr_fs::sqlite_util::open_in_memory().expect("in-memory db");
    run_migrations(&conn, &MIGRATIONS[..11]).expect("run up to v11");
    conn.execute_batch(
        "INSERT INTO proposal_sets (id, created_at) VALUES (1, 10);
         INSERT INTO proposals (id, set_id, seq, verb, status, source_volume_id, reversible, display_name, created_at)
             VALUES (1, 1, 0, 'trash', 'pending', 'root', 'restore_move', 'one folder', 10),
                    (2, 1, 1, 'trash', 'pending', 'root', 'restore_move', 'two folders', 10);
         INSERT INTO proposal_ops (group_id, seq, source_path, status, created_at) VALUES
             (1, 0, '/Users/someone/Downloads/a.dmg', 'pending', 10),
             (1, 1, '/Users/someone/Downloads/b.dmg', 'pending', 10),
             (2, 0, '/Users/someone/Downloads/a.dmg', 'pending', 10),
             (2, 1, '/Users/someone/Desktop/b.dmg', 'pending', 10);",
    )
    .expect("insert v11 rows");

    run_migrations(&conn, MIGRATIONS).expect("migrate to current");

    let folder = |id: i64| -> Option<String> {
        conn.query_row("SELECT source_folder FROM proposals WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .expect("source_folder exists")
    };
    assert_eq!(folder(1).as_deref(), Some("/Users/someone/Downloads"));
    assert_eq!(folder(2), None, "a group spanning folders names none");
}

/// The 15 tools that got another name, as a v18 database has them and as they're called now.
const RENAMED_TOOLS: [(&str, &str); 15] = [
    ("copy", "initiate_copy"),
    ("move", "initiate_move"),
    ("compress", "initiate_compress"),
    ("rename", "initiate_rename"),
    ("delete", "initiate_delete"),
    ("change_attributes", "initiate_change_attributes"),
    ("tag", "tag_in_pane"),
    ("mkdir", "create_folder_in_pane"),
    ("mkfile", "create_file_in_pane"),
    ("copy_items", "copy"),
    ("move_items", "move"),
    ("compress_items", "compress"),
    ("rename_items", "rename"),
    ("tag_items", "tag"),
    ("trash_items", "trash"),
];

/// A database at v18 with one conversation, and `rows` (role and stored text) as its messages.
fn v18_db_with(rows: &[(&str, String)]) -> Connection {
    let conn = cmdr_fs::sqlite_util::open_in_memory().expect("in-memory db");
    run_migrations(&conn, &MIGRATIONS[..18]).expect("run up to v18");
    conn.execute(
        "INSERT INTO conversations (id, title, created_at, updated_at) VALUES (100, 'old thread', 10, 10)",
        [],
    )
    .expect("a conversation");
    for (seq, (role, text)) in rows.iter().enumerate() {
        conn.execute(
            "INSERT INTO messages (conversation_id, seq, role, content_blocks, text_for_search, created_at)
             VALUES (100, ?1, ?2, ?3, 'copy the invoices', 10)",
            rusqlite::params![seq as i64, role, text],
        )
        .expect("a message");
    }
    conn
}

fn stored_texts(conn: &Connection) -> Vec<String> {
    conn.prepare("SELECT content_blocks FROM messages ORDER BY seq")
        .and_then(|mut stmt| stmt.query_map([], |row| row.get(0))?.collect())
        .expect("the messages")
}

/// A stored `copy` opened a dialog, and today's `copy` copies: an old chat keeps saying what it did, called
/// directly or through `use_tool`. Running the ladder again changes nothing, or `copy` would move on.
#[test]
fn a_v18_dbs_calls_take_their_tools_new_names_once() {
    let calls = |name: fn(&(&'static str, &'static str)) -> &'static str| -> String {
        let parts: Vec<String> = RENAMED_TOOLS
            .iter()
            .map(name)
            .flat_map(|tool| {
                [
                    format!(r#"{{"tool_call":{{"call_id":"a","tool":"{tool}","arguments":{{"pane":"left"}}}}}}"#),
                    format!(
                        r#"{{"tool_call":{{"call_id":"b","tool":"use_tool","arguments":{{"name":"{tool}","params":{{"name":"copy"}}}}}}}}"#
                    ),
                ]
            })
            .collect();
        format!(r#"[{{"text":"I'll copy it."}},{}]"#, parts.join(","))
    };
    let conn = v18_db_with(&[("assistant", calls(|(old, _)| old))]);

    run_migrations(&conn, MIGRATIONS).expect("migrate to current");
    assert_eq!(stored_texts(&conn), [calls(|(_, new)| new)]);

    run_migrations(&conn, MIGRATIONS).expect("a second open");
    assert_eq!(stored_texts(&conn), [calls(|(_, new)| new)], "each is renamed once");

    let found: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM messages_fts WHERE messages_fts MATCH 'invoices'",
            [],
            |row| row.get(0),
        )
        .expect("the search index");
    assert_eq!(found, 1, "search still finds the message, once");
}

/// Only a call is renamed, to the letter: an answer, a text, another tool, and a provider's own state stay as
/// they were, and a row nobody can read keeps no database from opening.
#[test]
fn a_v18_db_keeps_everything_but_the_calls_names() {
    let untouched = [
        ("user", r#"[{"text":"rename and copy_items"},{"envelope":"tag"}]"#),
        (
            "assistant",
            r#"[{"tool_call":{"call_id":"c","tool":"select","arguments":{"pane":"left","name":"copy"}}}]"#,
        ),
        (
            "assistant",
            r#"[{"tool_call":{"call_id":"d","tool":"tool_details","arguments":{"names":["compress"]}}}]"#,
        ),
        (
            "assistant",
            r#"[{"tool_call":{"call_id":"e","tool":"use_tool","arguments":"{not json"}}]"#,
        ),
        (
            "assistant",
            r#"[{"tool_call":{"call_id":"f","tool":"use_tool","arguments":{"name":5}}}, "copy", 7]"#,
        ),
        (
            "tool",
            r#"[{"tool_result":{"call_id":"d","content":{"tools":[{"name":"compress"}],"requested":"delete"},"elided":false}}]"#,
        ),
        ("event", r#"{"tool_call":{"tool":"copy"}}"#),
        ("assistant", r#"{"tool_call":{"tool":"copy"}}"#),
        ("assistant", "not json"),
    ];
    let rows: Vec<(&str, String)> = untouched.iter().map(|(role, text)| (*role, text.to_string())).collect();
    let conn = v18_db_with(&rows);
    run_migrations(&conn, MIGRATIONS).expect("migrate to current");
    assert_eq!(stored_texts(&conn), untouched.map(|(_, text)| text.to_string()));

    let odd = r#"[{"reasoning":{"provider":"gemini","blob":{"z":1.50,"a":"\u00e9","n":12345678901234567890}}},{"tool_call":{"call_id":"g","tool":"NAME","arguments":{"z":1,"a":[]},"reasoning":{"provider":"gemini","blob":{"sig":"x\/y"}}}}]"#;
    let conn = v18_db_with(&[("assistant", odd.replace("NAME", "move_items"))]);
    run_migrations(&conn, MIGRATIONS).expect("migrate to current");
    assert_eq!(stored_texts(&conn), [odd.replace("NAME", "move")]);
}

// ── Token round-trips + uniqueness ─────────────────────────────────────────────

#[test]
fn conversation_origin_tokens_round_trip() {
    assert_token_round_trip(
        &[
            ConversationOrigin::Notification,
            ConversationOrigin::QuietWakes,
            ConversationOrigin::AboutThis,
        ],
        |o| o.as_token(),
        ConversationOrigin::from_token,
    );
}

/// Cloud AI consent round-trips through the `meta` table: absent → recorded (version +
/// timestamp) → cleared. A partial/absent record reads as no consent, so the gate stays closed.
#[test]
fn cloud_ai_consent_round_trips() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = AgentStore::open(&main_db_path(dir.path()), never_unreadable).expect("open");
    let conn = store.conn();

    assert!(
        get_consent(conn, ConsentRecord::CloudAi).expect("read").is_none(),
        "no consent on a fresh DB"
    );

    set_cloud_ai_consent(conn, 1, 1_760_000_000).expect("record consent");
    let recorded = get_consent(conn, ConsentRecord::CloudAi)
        .expect("read")
        .expect("consent present");
    assert_eq!(recorded.version, 1);
    assert_eq!(recorded.at, 1_760_000_000);

    // Re-accepting a newer copy version overwrites in place.
    set_cloud_ai_consent(conn, 2, 1_760_000_100).expect("re-record");
    assert_eq!(
        get_consent(conn, ConsentRecord::CloudAi)
            .expect("read")
            .expect("present")
            .version,
        2
    );

    clear_cloud_ai_consent(conn).expect("clear");
    assert!(
        get_consent(conn, ConsentRecord::CloudAi).expect("read").is_none(),
        "cleared consent reads absent"
    );
}

/// The legacy Ask Cmdr record is a separate pair of keys that nothing writes any more: recording
/// and clearing cloud consent leaves it exactly as it was, and the legacy read still sees it (the
/// one-time Ask Cmdr on/off mapping depends on that).
#[test]
fn cloud_ai_consent_leaves_the_legacy_ask_cmdr_record_untouched() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = AgentStore::open(&main_db_path(dir.path()), never_unreadable).expect("open");
    let conn = store.conn();

    set_legacy_ask_cmdr_consent_for_tests(conn, 4, 1_750_000_000);
    assert!(
        get_consent(conn, ConsentRecord::CloudAi).expect("read").is_none(),
        "an Ask Cmdr opt-in grants no cloud consent"
    );

    set_cloud_ai_consent(conn, 1, 1_760_000_000).expect("record cloud consent");
    clear_cloud_ai_consent(conn).expect("clear cloud consent");

    let legacy = get_consent(conn, ConsentRecord::AskCmdrLegacy)
        .expect("read")
        .expect("legacy record still there");
    assert_eq!(legacy.version, 4);
    assert_eq!(legacy.at, 1_750_000_000);
}

/// Read-only connections open with the smaller page cache, write connections
/// with the bigger one. Both are upper bounds drawn from the process-wide slab;
/// budgets and rationale: `cmdr_fs::sqlite_util`.
#[test]
fn read_connections_get_a_smaller_page_cache_than_write_connections() {
    use cmdr_fs::sqlite_util::{READ_PAGE_CACHE_KIB, WRITE_PAGE_CACHE_KIB, page_cache_kib};

    let dir = tempfile::tempdir().expect("temp dir");
    let path = main_db_path(dir.path());
    let write = open_write_connection(&path).expect("write conn");
    let read = open_read_connection(&path).expect("read conn");

    assert_eq!(page_cache_kib(&write), WRITE_PAGE_CACHE_KIB);
    assert_eq!(page_cache_kib(&read), READ_PAGE_CACHE_KIB);
}
