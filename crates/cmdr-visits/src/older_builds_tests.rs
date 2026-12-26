//! Moving an older build's visits out of its combined importance store: every crash
//! point between its steps, a re-run after a partial move, and the files it must
//! leave alone. What's at stake is the user's navigation history, so each test
//! states the visit rows it expects to find, counted exactly once.

use std::path::{Path, PathBuf};

use cmdr_fs::sqlite_util;
use cmdr_fs::testing::test_volume_id;

use super::*;
use crate::file::{all_visits, bump, open_for_writing};

const ID: &str = "root";

/// The schema-3 combined store every older build wrote: weights AND visits.
const LEGACY_SCHEMA: &str = "
    CREATE TABLE weights (
        path_folded TEXT PRIMARY KEY, path TEXT NOT NULL, score REAL NOT NULL,
        signals TEXT NOT NULL, as_of_generation INTEGER NOT NULL
    ) WITHOUT ROWID;
    CREATE TABLE visits (
        path_folded TEXT PRIMARY KEY, path TEXT NOT NULL,
        visit_count INTEGER NOT NULL DEFAULT 0, last_visit_secs INTEGER NOT NULL DEFAULT 0
    ) WITHOUT ROWID;
    CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
    INSERT INTO meta VALUES ('schema_version', '3');
    INSERT INTO meta VALUES ('recompute_generation', '9');
";

/// A data dir, with the index's caches in a folder of their own as the app lays them
/// out, or in the same one.
struct Dirs {
    root: tempfile::TempDir,
    index_shares_the_dir: bool,
}

impl Dirs {
    fn apart() -> Self {
        Self {
            root: tempfile::tempdir().expect("temp dir"),
            index_shares_the_dir: false,
        }
    }

    fn together() -> Self {
        Self {
            index_shares_the_dir: true,
            ..Self::apart()
        }
    }

    fn data(&self) -> &Path {
        self.root.path()
    }

    fn old(&self) -> PathBuf {
        combined_store(self.data(), &test_volume_id(ID))
    }

    fn visits(&self) -> PathBuf {
        file::path_of(self.data(), &test_volume_id(ID))
    }

    fn run(&self) -> Moved {
        move_visits(self.data(), self.index_shares_the_dir)
    }
}

/// Write an older build's combined store at `path` holding `visits` as
/// `(path, count, last)`, plus one weight row, closed cleanly.
fn write_legacy(path: &Path, visits: &[(&str, i64, i64)]) {
    let conn = sqlite_util::open(path).expect("open");
    conn.execute_batch("PRAGMA journal_mode = WAL;").expect("wal");
    conn.execute_batch(LEGACY_SCHEMA).expect("schema");
    conn.execute(
        "INSERT INTO weights VALUES ('/users/me', '/Users/me', 0.7, '{}', 9)",
        [],
    )
    .expect("weight");
    for (p, count, last) in visits {
        conn.execute(
            "INSERT INTO visits VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![normalize_for_comparison(p), p, count, last],
        )
        .expect("visit");
    }
}

/// What a killed older build leaves: the combined store whose visit rows are
/// only in its `-wal`, never checkpointed. Built by copying the files out from
/// under a connection that's still open.
fn write_crashed_legacy(path: &Path, visits: &[(&str, i64, i64)]) {
    let scratch = tempfile::tempdir().expect("scratch");
    let live = scratch.path().join("live.db");
    let conn = sqlite_util::open(&live).expect("open");
    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;")
        .expect("wal");
    conn.execute_batch(LEGACY_SCHEMA).expect("schema");
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .expect("checkpoint the schema");
    for (p, count, last) in visits {
        conn.execute(
            "INSERT INTO visits VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![normalize_for_comparison(p), p, count, last],
        )
        .expect("visit");
    }
    let [live_db, live_wal, _] = sqlite_util::database_files(&live);
    let [db, wal, _] = sqlite_util::database_files(path);
    std::fs::copy(&live_db, &db).expect("copy db");
    std::fs::copy(&live_wal, &wal).expect("copy wal");
    assert!(
        std::fs::metadata(&wal).expect("wal").len() > 0,
        "the rows must be in the WAL"
    );
    drop(conn);
}

/// A store with weights and no `visits` table, as this build's index keeps one.
fn write_weights_only(path: &Path) {
    write_legacy(path, &[]);
    sqlite_util::open(path)
        .expect("open")
        .execute_batch("DROP TABLE visits; UPDATE meta SET value = '4' WHERE key = 'schema_version';")
        .expect("weights only");
}

fn holds_visits(db: &Path) -> bool {
    sqlite_util::open(db)
        .and_then(|conn| conn.query_row("SELECT EXISTS (SELECT 1 FROM visits)", [], |row| row.get(0)))
        .unwrap_or(false)
}

fn none_of(db: &Path) -> bool {
    sqlite_util::database_files(db).iter().all(|file| !file.exists())
}

fn rows(visits: &[(&str, u64, u64)]) -> Vec<(String, u64, u64)> {
    let mut rows: Vec<_> = visits.iter().map(|(p, c, l)| (p.to_string(), *c, *l)).collect();
    rows.sort();
    rows
}

const TWO_VISITS: [(&str, i64, i64); 2] = [("/Users/me/projects", 12, 1_000), ("/Users/me/Downloads", 3, 900)];

fn two_visits() -> Vec<(String, u64, u64)> {
    rows(&[("/Users/me/projects", 12, 1_000), ("/Users/me/Downloads", 3, 900)])
}

// ── The whole split ──────────────────────────────────────────────────────────

#[test]
fn the_visits_move_to_their_own_file_and_the_old_store_goes() {
    let d = Dirs::apart();
    write_legacy(&d.old(), &TWO_VISITS);

    let report = d.run();

    assert_eq!(report.moved, [(test_volume_id(ID), 2)]);
    assert!(report.discarded.is_empty() && report.left.is_empty(), "{report:?}");
    assert_eq!(all_visits(&d.visits()), two_visits());
    assert!(none_of(&d.old()), "the old file and its sidecars are gone");
}

/// Rows an older build committed but never checkpointed live only in the `-wal`.
/// They count as much as any other.
#[test]
fn visits_only_in_the_old_write_ahead_log_come_over_too() {
    let d = Dirs::apart();
    write_crashed_legacy(&d.old(), &TWO_VISITS);

    let report = d.run();

    assert_eq!(report.moved, [(test_volume_id(ID), 2)]);
    assert_eq!(all_visits(&d.visits()), two_visits());
    assert!(none_of(&d.old()));
}

#[test]
fn an_empty_visit_table_still_splits_and_the_old_store_goes() {
    let d = Dirs::apart();
    write_legacy(&d.old(), &[]);

    let report = d.run();

    assert_eq!(report.moved, [(test_volume_id(ID), 0)]);
    assert!(all_visits(&d.visits()).is_empty());
    assert!(none_of(&d.old()));
}

#[test]
fn with_no_old_store_nothing_happens() {
    let d = Dirs::apart();

    assert_eq!(d.run(), Moved::default());
    assert!(!d.visits().exists(), "no visits file is created for nothing");
}

/// Every volume splits on its own: one that can't doesn't hold up the others.
#[test]
fn each_volume_splits_on_its_own() {
    let smb_nas = test_volume_id("smb-nas");
    let d = Dirs::apart();
    write_legacy(&d.old(), &TWO_VISITS);
    let other = combined_store(d.data(), &smb_nas);
    write_legacy(&other, &[("/share/photos", 1, 5)]);
    std::fs::create_dir(file::path_of(d.data(), &smb_nas)).expect("block it");

    let report = d.run();

    assert_eq!(report.moved, [(test_volume_id(ID), 2)]);
    assert_eq!(report.left.len(), 1);
    assert_eq!(report.left[0].0, smb_nas.clone());
    assert!(none_of(&d.old()));
    assert!(other.exists());
}

// ── Crash points ─────────────────────────────────────────────────────────────

/// Step 1 done, step 2 not: the old file carries its token, nothing was copied. The
/// re-run copies once.
#[test]
fn a_crash_after_the_token_redoes_the_copy_once() {
    let d = Dirs::apart();
    write_legacy(&d.old(), &TWO_VISITS);
    let token = stamp_token(&sqlite_util::open(&d.old()).expect("open")).expect("token");

    let report = d.run();

    assert_eq!(report.moved, [(test_volume_id(ID), 2)]);
    assert_eq!(all_visits(&d.visits()), two_visits());
    let marked: i64 = sqlite_util::open(&d.visits())
        .expect("visits")
        .query_row("SELECT rows FROM split_from WHERE token = ?1", [&token], |r| r.get(0))
        .expect("the token the old file carried is the one marked");
    assert_eq!(marked, 2);
}

/// Step 2 interrupted before its commit: the transaction rolls back whole, so the
/// new file holds none of it and no mark. The re-run copies once.
#[test]
fn a_crash_inside_the_copy_leaves_nothing_half_copied() {
    let d = Dirs::apart();
    write_legacy(&d.old(), &TWO_VISITS);
    {
        let old = sqlite_util::open(&d.old()).expect("open");
        let token = stamp_token(&old).expect("token");
        let mut new = open_for_writing(&d.visits()).expect("new");
        let tx = new.transaction().expect("tx");
        tx.execute(
            "INSERT INTO visits VALUES ('/users/me/projects', '/Users/me/projects', 12, 1000)",
            [],
        )
        .expect("half the copy");
        tx.execute("INSERT INTO split_from VALUES (?1, 2, 0)", [&token])
            .expect("mark");
        // Dropped without a commit: what a crash before the commit leaves.
    }
    assert!(all_visits(&d.visits()).is_empty(), "test setup: nothing landed");

    d.run();

    assert_eq!(all_visits(&d.visits()), two_visits());
    assert!(none_of(&d.old()));
}

/// Step 2 committed, step 3 not: the old file is still there with its token
/// marked. The re-run deletes it and copies nothing, so no visit counts twice.
#[test]
fn a_crash_after_the_copy_only_deletes_the_old_store() {
    let d = Dirs::apart();
    write_legacy(&d.old(), &TWO_VISITS);
    let copied = copy_visits(&open_old(&d.old()).expect("open").expect("visits"), &d.visits(), now()).expect("copy");
    assert_eq!(copied, 2, "test setup: the copy committed");

    let report = d.run();

    assert_eq!(
        report.moved,
        [(test_volume_id(ID), 0)],
        "nothing copied the second time"
    );
    assert_eq!(all_visits(&d.visits()), two_visits(), "each visit counted once");
    assert!(none_of(&d.old()));
}

/// Step 3 interrupted between unlinks: the database is gone but a sidecar isn't.
/// The re-run deletes it, which matters most when both dirs are one folder: the
/// weights store created at that path next must never replay a stray log.
#[test]
fn a_crash_inside_the_delete_leaves_sidecars_the_next_run_clears() {
    for d in [Dirs::apart(), Dirs::together()] {
        write_legacy(&d.old(), &TWO_VISITS);
        d.run();
        let [_, wal, shm] = sqlite_util::database_files(&d.old());
        std::fs::write(&wal, b"a log that belongs to no database").expect("stray wal");
        std::fs::write(&shm, [0u8; 64]).expect("stray shm");

        let report = d.run();

        assert_eq!(report.discarded, [test_volume_id(ID)]);
        assert!(none_of(&d.old()));
        assert_eq!(all_visits(&d.visits()), two_visits(), "the visits are untouched");
    }
}

/// A finished split re-run is a no-op.
#[test]
fn a_second_run_after_a_full_split_does_nothing() {
    let d = Dirs::apart();
    write_legacy(&d.old(), &TWO_VISITS);
    d.run();

    assert_eq!(d.run(), Moved::default());
    assert_eq!(all_visits(&d.visits()), two_visits());
}

// ── Files it must handle with care ──────────────────────────────────────────

/// A file SQLite can't read as a database may still hold visits, so it's kept, under a
/// name no build opens, and it's never picked up again.
#[test]
fn an_unreadable_old_store_is_set_aside_whole() {
    let d = Dirs::apart();
    let bytes = b"this was never a database, just bytes that say so";
    std::fs::write(d.old(), bytes).expect("garbage");

    let report = d.run();

    assert_eq!(report.set_aside, [test_volume_id(ID)]);
    assert!(none_of(&d.old()));
    let kept = d.data().join("importance-root.db.unsound-1");
    assert_eq!(std::fs::read(&kept).expect("kept"), bytes);
    assert_eq!(d.run(), Moved::default(), "the next launch leaves it alone");
    assert!(all_visits(&d.visits()).is_empty());
}

/// A passing failure (here, the visits file's path is taken by a folder) never
/// costs the history: the old file stays whole for the next launch.
#[test]
fn a_failure_that_may_pass_leaves_the_old_store_whole() {
    let d = Dirs::apart();
    write_legacy(&d.old(), &TWO_VISITS);
    std::fs::create_dir(d.visits()).expect("block the visits file");

    let report = d.run();

    assert_eq!(report.left.len(), 1, "{report:?}");
    assert!(holds_visits(&d.old()), "every visit still there");

    std::fs::remove_dir(d.visits()).expect("unblock");
    let report = d.run();
    assert_eq!(report.moved, [(test_volume_id(ID), 2)]);
    assert_eq!(all_visits(&d.visits()), two_visits());
}

/// With the dirs apart, an importance file in the data dir that holds no visits is
/// nobody's: this build keeps its weights elsewhere.
#[test]
fn apart_a_weights_only_file_in_the_data_dir_is_a_stray() {
    let d = Dirs::apart();
    write_weights_only(&d.old());

    let report = d.run();

    assert_eq!(report.discarded, [test_volume_id(ID)]);
    assert!(none_of(&d.old()));
}

/// With one folder, the weights store sits at the old path, and it's this build's
/// own: left alone, rows and all.
#[test]
fn together_this_builds_weights_store_is_left_alone() {
    let d = Dirs::together();
    write_weights_only(&d.old());
    let before = std::fs::read(d.old()).expect("weights");
    bump(&open_for_writing(&d.visits()).expect("visits"), "/Users/me", 1).expect("visit");

    assert_eq!(d.run(), Moved::default());

    assert_eq!(std::fs::read(d.old()).expect("still there"), before);
    assert_eq!(all_visits(&d.visits()), rows(&[("/Users/me", 1, 1)]));
}

/// With one folder the combined store IS at the weights path; it splits the same.
#[test]
fn together_the_combined_store_splits_too() {
    let d = Dirs::together();
    write_legacy(&d.old(), &TWO_VISITS);

    let report = d.run();

    assert_eq!(report.moved, [(test_volume_id(ID), 2)]);
    assert_eq!(all_visits(&d.visits()), two_visits());
    assert!(none_of(&d.old()));
}

/// Unix seconds now, for visits an older build records AFTER a split.
fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_secs() as i64
}

/// The downgrade round trip: after a split, an older build finds no combined store,
/// starts a fresh one and records visits in it, and the user upgrades again. That
/// file is a different one (a new token) whose visits all happened after the split,
/// so they ADD to what the visits file already holds.
#[test]
fn a_downgrade_round_trip_merges_both_histories() {
    let d = Dirs::apart();
    write_legacy(&d.old(), &TWO_VISITS);
    d.run();

    // The older build's session: one known folder again, one new.
    let later = now() + 100;
    write_legacy(
        &d.old(),
        &[("/Users/me/projects", 2, later), ("/Users/me/Music", 1, later)],
    );

    let report = d.run();

    assert_eq!(report.moved, [(test_volume_id(ID), 2)]);
    assert_eq!(
        all_visits(&d.visits()),
        rows(&[
            ("/Users/me/projects", 14, later as u64),
            ("/Users/me/Downloads", 3, 900),
            ("/Users/me/Music", 1, later as u64),
        ])
    );
    assert!(none_of(&d.old()));
}

/// The copy commits and marks its token, the delete fails, and the user runs an
/// older build, which keeps recording into the SAME file (same token). The next
/// split adds exactly what that build wrote, never zero and never the whole file
/// again.
#[test]
fn an_older_build_writing_under_a_marked_token_adds_only_what_it_wrote() {
    let d = Dirs::apart();
    write_legacy(&d.old(), &TWO_VISITS);
    copy_visits(&open_old(&d.old()).expect("open").expect("visits"), &d.visits(), now()).expect("copy");

    // The older build's session in the combined file it still finds.
    let later = now() + 100;
    {
        let conn = sqlite_util::open(&d.old()).expect("open");
        conn.execute(
            "UPDATE visits SET visit_count = 15, last_visit_secs = ?1 WHERE path = '/Users/me/projects'",
            [later],
        )
        .expect("three more visits");
        conn.execute(
            "INSERT INTO visits VALUES (?1, '/Users/me/Music', 1, ?2)",
            rusqlite::params![normalize_for_comparison("/Users/me/Music"), later],
        )
        .expect("a new folder");
    }

    d.run();

    assert_eq!(
        all_visits(&d.visits()),
        rows(&[
            ("/Users/me/projects", 15, later as u64),
            ("/Users/me/Downloads", 3, 900),
            ("/Users/me/Music", 1, later as u64),
        ])
    );
    assert!(none_of(&d.old()));
}

/// Time Machine brings back a copy of the old combined store after the split,
/// taken either before the split stamped it or after. Its visits are history the
/// visits file already holds, so they add nothing.
#[test]
fn a_restored_copy_of_a_split_store_adds_nothing() {
    for stamped in [false, true] {
        let d = Dirs::apart();
        write_legacy(&d.old(), &TWO_VISITS);
        let backup = d.data().join("backup.db");
        if stamped {
            copy_visits(&open_old(&d.old()).expect("open").expect("visits"), &d.visits(), now()).expect("copy");
        }
        sqlite_util::open(&d.old())
            .expect("open")
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
            .expect("fold");
        std::fs::copy(d.old(), &backup).expect("back it up");
        d.run();

        std::fs::rename(&backup, d.old()).expect("restore it");
        d.run();

        assert_eq!(all_visits(&d.visits()), two_visits(), "stamped: {stamped}");
        assert!(none_of(&d.old()));
    }
}

/// Damage found in the NEW visits file mid-copy says nothing about the old one:
/// the old store stays whole for the next launch rather than being discarded.
#[test]
fn damage_in_the_new_visits_file_leaves_the_old_store_whole() {
    let d = Dirs::apart();
    write_legacy(&d.old(), &TWO_VISITS);
    {
        let conn = open_for_writing(&d.visits()).expect("new");
        let tx = conn.unchecked_transaction().expect("tx");
        for i in 0..2_000 {
            tx.execute(
                "INSERT INTO visits VALUES (?1, ?1, 1, 1)",
                [format!("/padding/folder-{i:05}-with-a-longer-name-to-fill-pages")],
            )
            .expect("pad");
        }
        tx.commit().expect("commit");
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").expect("fold");
    }
    let root_page: u64 = sqlite_util::open(&d.visits())
        .expect("open")
        .query_row("SELECT rootpage FROM sqlite_master WHERE name = 'visits'", [], |r| {
            r.get(0)
        })
        .expect("root page");
    {
        use std::io::{Seek, SeekFrom, Write};
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .open(d.visits())
            .expect("open file");
        file.seek(SeekFrom::Start((root_page - 1) * 4096)).expect("seek");
        file.write_all(&[0xFF; 4096]).expect("damage the visits table");
    }

    let report = d.run();

    assert_eq!(report.left.len(), 1, "{report:?}");
    assert!(report.discarded.is_empty(), "{report:?}");
    assert!(holds_visits(&d.old()), "every old visit still there");
}

/// The copy and the token are what the delete relies on, so both reach the disk
/// before it: full syncs, and `F_FULLFSYNC` on macOS.
#[test]
fn the_copy_and_the_token_are_written_durably() {
    let d = Dirs::apart();
    write_legacy(&d.old(), &TWO_VISITS);
    let pragma = |conn: &Connection, name: &str| -> i64 {
        conn.query_row(&format!("PRAGMA {name}"), [], |r| r.get(0)).expect(name)
    };
    let old = open_old(&d.old()).expect("open").expect("visits");
    let new = open_new(&d.visits()).expect("new");
    for conn in [&old, &new] {
        assert_eq!(pragma(conn, "synchronous"), 2, "FULL");
        assert_eq!(pragma(conn, "fullfsync"), 1);
        assert_eq!(pragma(conn, "checkpoint_fullfsync"), 1);
    }
}

/// The clock moved back after a split, so an older build's fresh visits carry
/// timestamps from before it. A row that beats what the ledger saw for its path is
/// still new history and adds, rather than being taken for a restored copy.
#[test]
fn a_clock_set_back_after_a_split_still_adds_a_downgrades_visits() {
    let d = Dirs::apart();
    write_legacy(&d.old(), &TWO_VISITS);
    d.run();

    write_legacy(
        &d.old(),
        &[("/Users/me/projects", 13, 500), ("/Users/me/Music", 1, 500)],
    );
    d.run();

    assert_eq!(
        all_visits(&d.visits()),
        rows(&[
            ("/Users/me/projects", 25, 1_000),
            ("/Users/me/Downloads", 3, 900),
            ("/Users/me/Music", 1, 500),
        ])
    );
}

/// The move runs off the caller's thread; whatever needs the visits waits for it.
#[test]
fn a_background_move_is_waited_for() {
    let d = Dirs::apart();
    write_legacy(&d.old(), &TWO_VISITS);

    let store = std::sync::Arc::new(crate::VisitStore::new(d.data()));
    store.move_older_builds_visits_in(Path::new("/a/folder/of/its/own"));
    let counts = store.counts(&test_volume_id(ID));

    assert_eq!(counts.get("/Users/me/projects"), Some(&12));
    assert_eq!(counts.len(), 2);
    assert!(none_of(&d.old()));
}
