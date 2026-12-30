//! The store over files of its own in temporary folders, over a file 0.66.0 wrote, and
//! over the combined stores 0.58.0 and 0.33.0 kept.

use std::path::Path;
use std::sync::Arc;

use cmdr_fs::name_fold::normalize_for_comparison;
use cmdr_fs::sqlite_util;
use cmdr_fs::testing::test_volume_id;

use super::*;
use crate::file::{all_visits, path_of};

/// `visits-root.db` as 0.66.0 wrote it: made by running that build's own importance
/// writer over an empty folder on a Mac, closed cleanly.
const FROM_0_66_0: &[u8] = include_bytes!("../testdata/visits-0.66.0.db");

const PROJECTS: &str = "/Users/test_user_1/projects";
const DOWNLOADS: &str = "/Users/test_user_1/Downloads";
const CAFE: &str = "/Users/test_user_1/caf\u{e9}";

fn known_to_0_66_0() -> Vec<(String, u64, u64)> {
    vec![
        (DOWNLOADS.to_string(), 3, 900),
        (CAFE.to_string(), 2, 950),
        (PROJECTS.to_string(), 12, 1_000),
    ]
}

fn root() -> VolumeId {
    test_volume_id("root")
}

/// A data dir holding the file 0.66.0 left.
fn data_dir_from_0_66_0() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = path_of(dir.path(), &root());
    std::fs::write(&db, FROM_0_66_0).expect("0.66.0's file");
    key_as_this_platform_does(&db);
    dir
}

/// Gives every row the key an older build would have written on the platform the test
/// runs on. The fixtures come from a Mac, whose keys ignore case, and a visits file
/// never changes platforms: on Linux, a Mac's keys would make every visit a second row.
fn key_as_this_platform_does(db: &Path) {
    let conn = sqlite_util::open(db).expect("open");
    let mut stmt = conn.prepare("SELECT path FROM visits").expect("prepare");
    let paths: Vec<String> = stmt
        .query_map([], |row| row.get(0))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("paths");
    for path in paths {
        conn.execute(
            "UPDATE visits SET path_folded = ?1 WHERE path = ?2",
            [&normalize_for_comparison(&path), &path],
        )
        .expect("key");
    }
}

/// The schema a file holds: every table's SQL, and the version it's stamped with.
fn shape_of(db: &Path) -> (Vec<String>, String) {
    let conn = sqlite_util::open(db).expect("open");
    let mut stmt = conn
        .prepare("SELECT sql FROM sqlite_master ORDER BY name")
        .expect("prepare");
    let tables = stmt
        .query_map([], |row| row.get(0))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("tables");
    let version = conn
        .query_row("SELECT value FROM meta WHERE key = 'schema_version'", [], |row| {
            row.get(0)
        })
        .expect("version");
    (tables, version)
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = cmdr_fs::dir_read::read_dir(dir)
        .expect("dir")
        .map(|entry| entry.expect("entry").file_name().into_string().expect("name"))
        .collect();
    names.sort();
    names
}

// ── A file 0.66.0 wrote, and going back to it ────────────────────────────────

#[test]
fn every_visit_0_66_0_kept_is_still_there_and_counts_on() {
    let dir = data_dir_from_0_66_0();
    let store = Arc::new(VisitStore::new(dir.path()));
    store.move_older_builds_visits_in(Path::new("/a/folder/of/its/own"));

    let counts = store.counts(&root());
    assert_eq!(counts.len(), 3);
    assert_eq!(counts[PROJECTS], 12);
    assert_eq!(counts[DOWNLOADS], 3);
    assert_eq!(counts[CAFE], 2);

    store.record(&root(), PROJECTS, 2_000).expect("visit");
    let mut expected = known_to_0_66_0();
    expected[2] = (PROJECTS.to_string(), 13, 2_000);
    assert_eq!(all_visits(&path_of(dir.path(), &root())), expected);
}

/// The file keeps 0.66.0's exact tables and version, whether this build starts it or
/// adds to it, which is what lets that build open it.
#[test]
fn the_file_keeps_the_format_0_66_0_knows() {
    let theirs = data_dir_from_0_66_0();
    let expected = shape_of(&path_of(theirs.path(), &root()));
    assert_eq!(expected.1, "1");

    let store = VisitStore::new(theirs.path());
    store.record(&root(), PROJECTS, 2_000).expect("visit");
    assert_eq!(shape_of(&path_of(theirs.path(), &root())), expected, "added to");

    let ours = tempfile::tempdir().expect("temp dir");
    VisitStore::new(ours.path())
        .record(&root(), PROJECTS, 1)
        .expect("visit");
    assert_eq!(shape_of(&path_of(ours.path(), &root())), expected, "started here");
}

/// 0.66.0's own way in: its weights connection ATTACHes the visits file, bumps through
/// the unqualified table name, and its pass reads the counts on a read-only connection.
/// The statements are that build's (`importance/store/visits.rs` and
/// `scheduler/recompute.rs` at tag v0.66.0).
#[test]
fn going_back_to_0_66_0_finds_every_visit_and_coming_forward_again_does_too() {
    let dir = data_dir_from_0_66_0();
    let db = path_of(dir.path(), &root());
    let store = VisitStore::new(dir.path());
    store.record(&root(), "/Users/test_user_1/new", 3_000).expect("visit");

    {
        let conn = sqlite_util::open(&dir.path().join("weights.db")).expect("weights");
        conn.execute("ATTACH DATABASE ?1 AS visit_log", [db.to_str().expect("utf-8")])
            .expect("attach");
        conn.execute_batch("PRAGMA visit_log.synchronous = NORMAL;")
            .expect("pragma");
        conn.execute(
            "INSERT INTO visits (path_folded, path, visit_count, last_visit_secs) VALUES (?1, ?2, 1, ?3)
             ON CONFLICT(path_folded) DO UPDATE SET visit_count = visit_count + 1, last_visit_secs = ?3",
            rusqlite::params![normalize_for_comparison(PROJECTS), PROJECTS, 4_000],
        )
        .expect("0.66.0 records a visit");
        let read = sqlite_util::open_read_only(&db).expect("read-only");
        let seen: i64 = read
            .query_row(
                "SELECT COUNT(*) FROM (SELECT path, visit_count FROM visits)",
                [],
                |row| row.get(0),
            )
            .expect("0.66.0 reads the counts");
        assert_eq!(seen, 4);
    }

    let counts = store.counts(&root());
    assert_eq!(counts[PROJECTS], 13);
    assert_eq!(counts["/Users/test_user_1/new"], 1);
    assert_eq!(counts.len(), 4);
}

// ── Combined stores, in the schemas that shipped ─────────────────────────────

/// What 0.34.0 to 0.58.0 kept (schema 3), as `CREATE_TABLES_SQL` had it at v0.58.0.
const SCHEMA_3: &str = "
    CREATE TABLE IF NOT EXISTS weights (
        path_folded      TEXT    PRIMARY KEY,
        path             TEXT    NOT NULL,
        score            REAL    NOT NULL,
        signals          TEXT    NOT NULL,
        as_of_generation INTEGER NOT NULL
    ) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS visits (
        path_folded     TEXT    PRIMARY KEY,
        path            TEXT    NOT NULL,
        visit_count     INTEGER NOT NULL DEFAULT 0,
        last_visit_secs INTEGER NOT NULL DEFAULT 0
    ) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS meta (
        key   TEXT PRIMARY KEY,
        value TEXT NOT NULL
    ) WITHOUT ROWID;
    INSERT INTO meta VALUES ('schema_version', '3');
    INSERT INTO visits VALUES ('/users/test_user_1/projects', '/Users/test_user_1/projects', 5, 700);
";

/// What builds before that kept (schema 2), as it was at v0.33.0: no folded key, and
/// the custom collation in the primary key.
const SCHEMA_2: &str = "
    CREATE TABLE IF NOT EXISTS weights (
        path             TEXT    PRIMARY KEY COLLATE platform_case,
        score            REAL    NOT NULL,
        signals          TEXT    NOT NULL,
        as_of_generation INTEGER NOT NULL
    ) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS visits (
        path            TEXT    PRIMARY KEY COLLATE platform_case,
        visit_count     INTEGER NOT NULL DEFAULT 0,
        last_visit_secs INTEGER NOT NULL DEFAULT 0
    ) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS meta (
        key   TEXT PRIMARY KEY,
        value TEXT NOT NULL
    ) WITHOUT ROWID;
    INSERT INTO meta VALUES ('schema_version', '2');
    INSERT INTO visits VALUES ('/Users/test_user_1/projects', 5, 700);
";

fn write_combined(dir: &Path, schema: &str) {
    let conn = sqlite_util::open(&dir.join("importance-root.db")).expect("open");
    conn.create_collation("platform_case", cmdr_fs::name_fold::compare_for_comparison)
        .expect("collation");
    conn.execute_batch("PRAGMA journal_mode = WAL;").expect("wal");
    conn.execute_batch(schema).expect("an older build's store");
    if schema == SCHEMA_3 {
        key_as_this_platform_does(&dir.join("importance-root.db"));
    }
}

/// Each shipped combined schema moves, onto nothing and onto a file 0.66.0 already
/// started, and running the move again adds nothing.
#[test]
fn visits_from_every_older_schema_move_in_and_count_once() {
    for (name, schema) in [("3", SCHEMA_3), ("2", SCHEMA_2)] {
        for with_newer_file in [false, true] {
            let dir = if with_newer_file {
                data_dir_from_0_66_0()
            } else {
                tempfile::tempdir().expect("temp dir")
            };
            write_combined(dir.path(), schema);

            let store = Arc::new(VisitStore::new(dir.path()));
            for run in 1..=2 {
                store.move_older_builds_visits_in(Path::new("/a/folder/of/its/own"));
                let counts = store.counts(&root());
                let what = format!("schema {name}, newer file {with_newer_file}, run {run}");
                assert_eq!(counts[PROJECTS], if with_newer_file { 17 } else { 5 }, "{what}");
                assert_eq!(counts.len(), if with_newer_file { 3 } else { 1 }, "{what}");
            }
            assert!(!dir.path().join("importance-root.db").exists(), "schema {name}");
        }
    }
}

// ── Recording and reading ────────────────────────────────────────────────────

/// A visit accumulates and is on disk once recorded, with nothing left open behind it.
#[test]
fn a_recorded_visit_accumulates_and_leaves_nothing_open() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = VisitStore::new(dir.path().join("not/there/yet"));
    store.record(&root(), "/Users/me/docs", 1_000).expect("visit 1");
    store.record(&root(), "/Users/me/docs", 2_000).expect("visit 2");

    let data = dir.path().join("not/there/yet");
    assert_eq!(names_in(&data), ["visits-root.db"], "the log is folded in");
    assert_eq!(
        all_visits(&path_of(&data, &root())),
        [("/Users/me/docs".to_string(), 2, 2_000)]
    );
}

/// A visit's `path` is stored as recorded: every shape a pane path takes reads back
/// byte for byte, and a trailing `/` is its own row.
#[test]
fn a_visit_path_reads_back_byte_for_byte_and_a_trailing_slash_is_its_own_row() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = VisitStore::new(dir.path());
    let visited = [
        "/Users/test_user_1/a b",
        "/srv/a\\b/c:d",
        "/Users/test_user_1/.config",
        "/Users/test_user_1/cafe\u{0301}",
        "sftp://test_user_1@testnas.local:22/srv/data",
        "/Users/test_user_1/docs",
        "/Users/test_user_1/docs/",
    ];
    for path in visited {
        store.record(&root(), path, 1).expect("visit");
    }

    let mut stored: Vec<String> = store.counts(&root()).into_keys().collect();
    stored.sort();
    let mut expected = visited.map(str::to_string);
    expected.sort();
    assert_eq!(stored, expected);
}

#[test]
fn reading_a_drive_nobody_visited_creates_nothing() {
    let dir = tempfile::tempdir().expect("temp dir");
    assert!(VisitStore::new(dir.path()).counts(&root()).is_empty());
    assert!(names_in(dir.path()).is_empty());
}

/// Threads recording at once lose nothing.
#[test]
fn visits_recorded_at_once_all_count() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = VisitStore::new(dir.path());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for at in 0..5 {
                    store.record(&root(), "/a", at).expect("visit");
                }
            });
        }
    });
    assert_eq!(store.counts(&root())["/a"], 20);
}

/// What a killed build leaves: visits committed to the log and never folded in.
#[test]
fn visits_only_in_the_write_ahead_log_survive() {
    let live = data_dir_from_0_66_0();
    let conn = sqlite_util::open(&path_of(live.path(), &root())).expect("open");
    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;")
        .expect("wal");
    file::bump(
        &conn,
        PROJECTS,
        Visits {
            count: 1,
            at_secs: 5_000,
        },
    )
    .expect("visit");

    let crashed = tempfile::tempdir().expect("temp dir");
    let from = sqlite_util::database_files(&path_of(live.path(), &root()));
    let to = sqlite_util::database_files(&path_of(crashed.path(), &root()));
    for i in [0, 1] {
        std::fs::copy(&from[i], &to[i]).expect("copy");
    }
    drop(conn);

    let store = VisitStore::new(crashed.path());
    assert_eq!(store.counts(&root())[PROJECTS], 13);
    store.record(&root(), PROJECTS, 6_000).expect("visit");
    assert_eq!(store.counts(&root())[PROJECTS], 14);
}

// ── A visit told is a visit kept ─────────────────────────────────────────────

/// Quitting right after a visit keeps it, though nothing had saved it yet.
#[test]
fn a_visit_told_right_before_quitting_is_kept() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = Arc::new(VisitStore::new(dir.path()));
    assert!(store.note(&root(), "/a", 1));

    assert!(store.save_before_quitting(Duration::from_secs(10)));

    assert_eq!(all_visits(&path_of(dir.path(), &root())), [("/a".to_string(), 1, 1)]);
}

/// A file another program holds can't hold up the quit: it gives up when its time is up.
#[test]
fn quitting_gives_up_on_a_file_that_stays_locked() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = Arc::new(VisitStore::new(dir.path()));
    store.record(&root(), "/a", 1).expect("visit");
    let holder = sqlite_util::open(&path_of(dir.path(), &root())).expect("open");
    holder.execute_batch("BEGIN EXCLUSIVE;").expect("lock");
    assert!(store.note(&root(), "/a", 2));

    assert!(!store.save_before_quitting(Duration::from_millis(50)));
}

/// Visits that couldn't be written wait in memory and go in with the next one, whichever
/// drive that one is on.
#[test]
fn a_visit_that_could_not_be_written_goes_in_with_the_next() {
    let dir = tempfile::tempdir().expect("temp dir");
    let other = test_volume_id("smb-testnas");
    let store = VisitStore::new(dir.path());
    std::fs::create_dir(path_of(dir.path(), &root())).expect("block the file");
    store.record(&root(), "/a", 1).expect_err("blocked");
    store.record(&root(), "/a", 2).expect_err("still blocked");
    store.record(&other, "/b", 3).expect_err("the first refusal comes back");
    assert_eq!(store.counts(&other)["/b"], 1, "one drive's trouble holds up no other");

    std::fs::remove_dir(path_of(dir.path(), &root())).expect("unblock");
    store.record(&root(), "/c", 4).expect("visit");

    assert_eq!(
        all_visits(&path_of(dir.path(), &root())),
        [("/a".to_string(), 2, 2), ("/c".to_string(), 1, 4)]
    );
    assert_eq!(store.counts(&other)["/b"], 1, "and nothing is written twice");
}

/// A burst asks for one save and no more, so a slow disk can't pile up threads.
#[test]
fn a_burst_asks_for_one_save() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = VisitStore::new(dir.path());
    let asked = (0..100).filter(|at| store.note(&root(), "/a", *at)).count();
    assert_eq!(asked, 1);

    store.save().expect("save");

    assert_eq!(store.counts(&root())["/a"], 100);
    assert!(store.note(&root(), "/a", 100), "a visit after the save asks again");
}

/// Forgetting a drive drops its visits that were still waiting, or the next save would
/// bring them back.
#[test]
fn forgetting_a_drive_drops_what_was_still_waiting() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = VisitStore::new(dir.path());
    assert!(store.note(&root(), "/a", 1));
    store.forget_drive(&root()).expect("forget");
    store.save().expect("save");
    assert!(names_in(dir.path()).is_empty());
}

/// Damage inside the table shows only once a visit is written, not on opening. The file is
/// set aside then too, or every later visit would be refused for good.
#[test]
fn damage_that_only_a_write_finds_sets_the_file_aside_too() {
    use std::io::{Seek, SeekFrom, Write};
    let dir = data_dir_from_0_66_0();
    let db = path_of(dir.path(), &root());
    let page: u64 = sqlite_util::open(&db)
        .expect("open")
        .query_row("SELECT rootpage FROM sqlite_master WHERE name = 'visits'", [], |r| {
            r.get(0)
        })
        .expect("root page");
    let mut file = std::fs::OpenOptions::new().write(true).open(&db).expect("open file");
    file.seek(SeekFrom::Start((page - 1) * 4096)).expect("seek");
    file.write_all(&[0xFF; 4096]).expect("damage the table");
    drop(file);

    let store = VisitStore::new(dir.path());
    store.record(&root(), "/a", 1).expect("a fresh file takes the visit");

    assert_eq!(store.counts(&root()), HashMap::from([("/a".to_string(), 1)]));
    assert!(
        dir.path().join("visits-root.db.unsound-1").exists(),
        "the damaged one is kept"
    );
}

/// The log is folded in and deleted after every save, so an order the drive's own cache
/// swapped could cost the whole file in a power cut. Full syncs on both rule that out.
#[test]
fn a_visit_is_written_through_the_drives_cache() {
    let dir = tempfile::tempdir().expect("temp dir");
    let conn = file::open_for_writing(&path_of(dir.path(), &root())).expect("open");
    for (name, on) in [("synchronous", 2), ("fullfsync", 1), ("checkpoint_fullfsync", 1)] {
        let value: i64 = conn.query_row(&format!("PRAGMA {name}"), [], |r| r.get(0)).expect(name);
        assert_eq!(value, on, "{name}");
    }
}

// ── Forgetting one folder ────────────────────────────────────────────────────

/// The row goes for good: a restart doesn't bring it back, the other folders keep theirs, and
/// the file keeps the format 0.66.0 opens.
#[test]
fn a_forgotten_folder_stays_forgotten_and_the_file_keeps_its_format() {
    let dir = data_dir_from_0_66_0();
    let db = path_of(dir.path(), &root());
    let shape = shape_of(&db);
    VisitStore::new(dir.path())
        .forget_folder(&root(), PROJECTS)
        .expect("forget");

    let restarted = VisitStore::new(dir.path());
    assert_eq!(all_visits(&db), known_to_0_66_0()[..2]);
    assert_eq!(shape_of(&db), shape);
    assert_eq!(names_in(dir.path()), ["visits-root.db"], "the log is folded in");
    // 0.66.0's own read of the counts.
    let seen: i64 = sqlite_util::open_read_only(&db)
        .expect("read-only")
        .query_row("SELECT COUNT(*) FROM (SELECT path, visit_count FROM visits)", [], |r| {
            r.get(0)
        })
        .expect("0.66.0 reads the counts");
    assert_eq!(seen, 2);

    restarted.record(&root(), PROJECTS, 9_000).expect("visit");
    assert_eq!(
        restarted.visits(&root())[PROJECTS],
        (1, 9_000),
        "it counts from one again"
    );
}

/// Its name leaves the file too, not only the table.
#[test]
fn a_forgotten_folder_leaves_no_trace_in_the_file() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = VisitStore::new(dir.path());
    store.record(&root(), "/a/kept", 1).expect("visit");
    store.record(&root(), "/a/embarrassing", 1).expect("visit");
    let holds = |needle: &[u8]| {
        let bytes = std::fs::read(path_of(dir.path(), &root())).expect("file");
        bytes.windows(needle.len()).any(|window| window == needle)
    };
    assert!(holds(b"embarrassing"));

    store.forget_folder(&root(), "/a/embarrassing").expect("forget");

    assert!(!holds(b"embarrassing"));
    assert!(holds(b"kept"));
}

/// Folders below it, another drive's folder at the same path, and a drive with no visits.
#[test]
fn forgetting_a_folder_touches_nothing_else() {
    let dir = tempfile::tempdir().expect("temp dir");
    let other = test_volume_id("smb-testnas");
    let store = VisitStore::new(dir.path());
    for path in ["/a", "/a/b", "/ab"] {
        store.record(&root(), path, 1).expect("visit");
    }
    store.record(&other, "/a", 1).expect("visit");

    store.forget_folder(&root(), "/a").expect("forget");
    store
        .forget_folder(&root(), "/never/visited")
        .expect("nothing to forget");
    store
        .forget_folder(&test_volume_id("never-visited"), "/a")
        .expect("no file");

    assert_eq!(
        all_visits(&path_of(dir.path(), &root())),
        [("/a/b".to_string(), 1, 1), ("/ab".to_string(), 1, 1)]
    );
    assert_eq!(names_in(dir.path()), ["visits-root.db", "visits-smb-testnas.db"]);
    assert_eq!(store.counts(&other)["/a"], 1);
}

/// A visit told and not saved yet would bring the folder back with the next save.
#[test]
fn forgetting_a_folder_drops_its_visits_that_were_still_waiting() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = VisitStore::new(dir.path());
    assert!(store.note(&root(), "/a", 1));
    assert!(!store.note(&root(), "/b", 1));

    store.forget_folder(&root(), "/a").expect("forget");
    store.save().expect("save");

    assert_eq!(store.counts(&root()), HashMap::from([("/b".to_string(), 1)]));
}

/// An older build's store whose move hasn't worked yet still holds the folder: the next
/// launch's move must not bring it back.
#[test]
fn the_next_move_does_not_bring_a_forgotten_folder_back() {
    for (name, schema) in [("3", SCHEMA_3), ("2", SCHEMA_2)] {
        let dir = data_dir_from_0_66_0();
        write_combined(dir.path(), schema);
        VisitStore::new(dir.path())
            .forget_folder(&root(), PROJECTS)
            .expect("forget");

        let store = Arc::new(VisitStore::new(dir.path()));
        store.move_older_builds_visits_in(Path::new("/a/folder/of/its/own"));

        let counts = store.counts(&root());
        assert!(!counts.contains_key(PROJECTS), "schema {name}");
        assert_eq!(counts.len(), 2, "schema {name}");
    }
}

// ── Nothing but a person's request deletes ───────────────────────────────────

/// A damaged file is kept beside the fresh one, log included, and reading it doesn't
/// touch it.
#[test]
fn a_damaged_file_is_set_aside_and_never_deleted() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = path_of(dir.path(), &root());
    let store = VisitStore::new(dir.path());

    for (nth, damage) in [b"not a database, once".as_slice(), b"not a database, twice"]
        .iter()
        .enumerate()
    {
        std::fs::write(&db, damage).expect("damage");
        assert!(store.counts(&root()).is_empty());
        assert_eq!(std::fs::read(&db).expect("untouched by a read"), *damage);

        store.record(&root(), "/a", 1).expect("a fresh file takes the visit");

        assert_eq!(store.counts(&root())["/a"], 1);
        let kept = dir.path().join(format!("visits-root.db.unsound-{}", nth + 1));
        assert_eq!(std::fs::read(kept).expect("kept"), *damage);
    }
}

#[test]
fn a_log_beside_a_damaged_file_goes_aside_with_it() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = path_of(dir.path(), &root());
    let [_, wal, shm] = sqlite_util::database_files(&db);
    std::fs::write(&db, b"damaged").expect("db");
    std::fs::write(&wal, b"its log").expect("wal");
    std::fs::write(&shm, b"its index").expect("shm");

    file::set_aside(&db).expect("set aside");

    assert_eq!(
        names_in(dir.path()),
        ["visits-root.db.unsound-1", "visits-root.db.unsound-1-wal"]
    );
}

/// Forgetting a drive takes everything kept about it, and nothing of another drive or
/// of the index.
#[test]
fn forgetting_a_drive_takes_all_of_its_visits_and_nobody_elses() {
    let dir = data_dir_from_0_66_0();
    write_combined(dir.path(), SCHEMA_3);
    for name in [
        "visits-root.db.unsound-1",
        "visits-root.db.unsound-1-wal",
        "importance-root.db.unsound-1",
    ] {
        std::fs::write(dir.path().join(name), b"damaged").expect("set aside earlier");
    }
    let others = [
        "visits-root-2.db",
        "visits-root-2.db.unsound-1",
        "index-root.db",
        "media-root.db",
        "main.db",
    ];
    for name in others {
        std::fs::write(dir.path().join(name), b"someone else's").expect("other");
    }

    let store = VisitStore::new(dir.path());
    store.forget_drive(&root()).expect("forget");

    let mut expected = others.map(str::to_string);
    expected.sort();
    assert_eq!(names_in(dir.path()), expected);
    assert!(store.counts(&root()).is_empty());
    store.forget_drive(&root()).expect("forgetting twice is fine");
}

/// In a host with one folder, the index's own weights sit where an older build's
/// combined store did. They aren't visits.
#[test]
fn forgetting_a_drive_leaves_a_weights_only_store() {
    let dir = data_dir_from_0_66_0();
    write_combined(
        dir.path(),
        &SCHEMA_3.replace("INSERT INTO visits", "DROP TABLE visits; --"),
    );

    VisitStore::new(dir.path()).forget_drive(&root()).expect("forget");

    assert_eq!(names_in(dir.path()), ["importance-root.db"]);
}

/// A forget at launch waits for the move, or the move would bring the history back.
#[test]
fn forgetting_waits_for_older_visits_to_finish_moving() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = Arc::new(VisitStore::new(dir.path()));
    *store.moving.lock_ignore_poison() = true;
    let done = MoveDone(Arc::clone(&store));
    let forget = {
        let store = Arc::clone(&store);
        std::thread::spawn(move || store.forget_drive(&root()))
    };

    std::fs::write(path_of(dir.path(), &root()), FROM_0_66_0).expect("the move writes its file");
    drop(done);
    forget.join().expect("thread").expect("forget");

    assert!(names_in(dir.path()).is_empty());
}

/// A panic in the move still lets everyone waiting go.
#[test]
fn a_panicking_move_still_lets_waiters_go() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = Arc::new(VisitStore::new(dir.path()));
    *store.moving.lock_ignore_poison() = true;
    let done = MoveDone(Arc::clone(&store));
    let panicked = std::thread::spawn(move || {
        let _done = done;
        panic!("the move panics");
    })
    .join();

    assert!(panicked.is_err());
    assert!(store.settled());
}

// ── The switch ───────────────────────────────────────────────────────────────

/// Off is a promise: nothing told before, and nothing told after, reaches the disk, by a save
/// or by quitting.
#[test]
fn switched_off_nothing_is_written_not_even_what_was_told_before() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = Arc::new(VisitStore::new(dir.path()));
    assert!(store.note(&root(), PROJECTS, 1), "told while counting");

    store.set_counting(false);

    assert!(!store.is_counting());
    assert!(!store.note(&root(), DOWNLOADS, 2), "nobody is asked to save");
    store.save().expect("nothing to save");
    assert!(store.save_before_quitting(Duration::from_secs(20)));
    assert!(names_in(dir.path()).is_empty(), "not even an empty file");
}

/// Switched back on, counting starts again, and what was opened in between stays uncounted.
#[test]
fn switched_back_on_only_new_visits_count() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = VisitStore::new(dir.path());
    store.record(&root(), PROJECTS, 1).expect("visit");
    store.set_counting(false);
    let _asked = store.note(&root(), PROJECTS, 2);
    assert_eq!(store.counts(&root())[PROJECTS], 1, "what was kept still reads");

    store.set_counting(true);
    assert!(store.note(&root(), PROJECTS, 3), "somebody has to save again");
    store.save().expect("save");

    assert_eq!(store.visits(&root())[PROJECTS], (2, 3));
}

/// A visit the disk refused waits for the next save. Switched off meanwhile, it's gone.
#[test]
fn a_refused_visit_does_not_outlive_the_switch() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = path_of(dir.path(), &root());
    std::fs::create_dir(&db).expect("a folder where the file goes");
    let store = VisitStore::new(dir.path());
    store.record(&root(), PROJECTS, 1).expect_err("refused");

    store.set_counting(false);
    std::fs::remove_dir(&db).expect("the way is free");
    store.set_counting(true);
    store.save().expect("save");

    assert!(names_in(dir.path()).is_empty());
}

/// Switching off waits for a save under way, and that save writes nothing more.
#[test]
fn switching_off_stops_a_save_under_way() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = Arc::new(VisitStore::new(dir.path()));
    let _asked = store.note(&root(), PROJECTS, 1);
    // The save, right where it waits for its turn.
    let turn = store.turn.lock_ignore_poison();
    let save = {
        let store = Arc::clone(&store);
        std::thread::spawn(move || store.save())
    };
    let switch = {
        let store = Arc::clone(&store);
        std::thread::spawn(move || store.set_counting(false))
    };
    while store.is_counting() {
        std::thread::yield_now();
    }
    drop(turn);
    switch.join().expect("switch");
    save.join().expect("thread").expect("save");

    assert!(names_in(dir.path()).is_empty());
}

// ── Deleting everything ──────────────────────────────────────────────────────

/// Every drive's visits go, whatever shape they're in and whether or not the drive is around,
/// and nothing that isn't visits.
#[test]
fn deleting_everything_takes_every_drives_visits_and_nothing_else() {
    let dir = data_dir_from_0_66_0();
    write_combined(dir.path(), SCHEMA_3);
    let phone = test_volume_id("mtp-test-phone-0123456789abcdef:65537");
    let store = VisitStore::new(dir.path());
    store.record(&phone, "/DCIM", 1).expect("visit");
    for name in [
        "visits-gone.db.unsound-1",
        "visits-gone.db.unsound-1-wal",
        "visits-crashed.db-wal",
        "importance-gone.db.unsound-1",
    ] {
        std::fs::write(dir.path().join(name), b"left over").expect("left over");
    }
    let others = ["index-root.db", "main.db", "media-root.db", "visits.txt"];
    for name in others {
        std::fs::write(dir.path().join(name), b"someone else's").expect("other");
    }
    let _asked = store.note(&root(), PROJECTS, 2);

    store.forget_everything().expect("delete");
    store.save().expect("nothing waits");

    assert_eq!(names_in(dir.path()), others);
    store.forget_everything().expect("deleting twice is fine");
}

#[test]
fn deleting_everything_with_no_folder_yet_is_fine() {
    let dir = tempfile::tempdir().expect("temp dir");
    VisitStore::new(dir.path().join("none"))
        .forget_everything()
        .expect("nothing");
}

// ── A server that moved ──────────────────────────────────────────────────────

/// A moved server keeps its visits, also those still waiting, and forgetting it at its new
/// address leaves nothing behind.
#[test]
fn a_moved_servers_visits_follow_it() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (old, new) = (test_volume_id("sftp-old"), test_volume_id("sftp-new"));
    let store = VisitStore::new(dir.path());
    store.record(&old, "/home/projects", 5).expect("visit");
    let _asked = store.note(&old, "/home/projects", 6);

    store.follow_moved_drive(&old, &new).expect("follow");
    store.save().expect("save");

    assert_eq!(store.visits(&new)["/home/projects"], (2, 6));
    assert!(store.visits(&old).is_empty());
    store.forget_drive(&new).expect("forget");
    assert!(names_in(dir.path()).is_empty());
}

/// Moving onto an address with visits of its own adds them up, and the later visit stays last.
#[test]
fn a_move_onto_known_visits_adds_them_up() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (old, new) = (test_volume_id("sftp-old"), test_volume_id("sftp-new"));
    let store = VisitStore::new(dir.path());
    store.record(&old, "/a", 5).expect("visit");
    store.record(&new, "/a", 9).expect("visit");
    store.record(&new, "/b", 1).expect("visit");

    store.set_counting(false);
    store
        .follow_moved_drive(&old, &new)
        .expect("a switched-off store still follows");
    store
        .follow_moved_drive(&new, &new)
        .expect("the same id is nothing to do");

    assert_eq!(
        all_visits(&path_of(dir.path(), &new)),
        [("/a".into(), 2, 9), ("/b".into(), 1, 1)]
    );
    assert_eq!(names_in(dir.path()), ["visits-sftp-new.db"]);
}
