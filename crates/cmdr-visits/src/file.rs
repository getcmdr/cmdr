//! `visits-{volume_id}.db`: one drive's visits on disk.
//!
//! ❗ **The format is shared with every build since 0.59.0**, which open this very file
//! after a downgrade. ❌ Never change a table, the schema stamp, or the file's name or
//! folder; an addition has to be one those builds ignore, with no new schema version.
//! `tests.rs` runs 0.66.0's own statements over what this writes.
//!
//! Not a cache: ❌ never deleted to recover from anything. A file SQLite calls unsound
//! is set aside beside a fresh one ([`set_aside`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use cmdr_fs::name_fold::normalize_for_comparison;
use cmdr_fs::sqlite_util;
use cmdr_fs::volume::VolumeId;
use rusqlite::Connection;

use crate::{VisitStoreError, Visits};

/// Stamped once and never acted on by a recreate.
const SCHEMA_VERSION: &str = "1";

/// What a set-aside file's name carries after the database's own. No build reads such
/// a name as a drive's database: it doesn't end in `.db`.
const UNSOUND: &str = ".unsound-";

// `visits` keys on the `normalize_for_comparison` fold of the path, BINARY, with the
// verbatim path beside it. `split_from` records each older build's combined store whose
// visits were moved in, by the token `older_builds.rs` stamps into it, and when;
// `split_rows` is the ledger of how much of each row each token contributed, so a
// re-run, or an older build that kept writing into the same file, adds only what's new
// (`older_builds.rs` § How a row merges).
const CREATE_TABLES: &str = "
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

    CREATE TABLE IF NOT EXISTS split_from (
        token   TEXT    PRIMARY KEY,
        rows    INTEGER NOT NULL,
        at_secs INTEGER NOT NULL
    ) WITHOUT ROWID;

    CREATE TABLE IF NOT EXISTS split_rows (
        token       TEXT    NOT NULL,
        path_folded TEXT    NOT NULL,
        visit_count INTEGER NOT NULL,
        PRIMARY KEY (token, path_folded)
    ) WITHOUT ROWID;
";

/// `volume_id`'s visits file in `data_dir`.
pub(crate) fn path_of(data_dir: &Path, volume_id: &VolumeId) -> PathBuf {
    data_dir.join(format!("visits-{volume_id}.db"))
}

/// Every drive with a visits file in `data_dir`, or a sidecar or a set-aside copy of one.
pub(crate) fn drives_in(data_dir: &Path) -> std::io::Result<Vec<VolumeId>> {
    drives_with_a(data_dir, "visits-", true)
}

/// Every drive `data_dir` holds a `{prefix}{volume_id}.db` for, or a sidecar of one, or (with
/// `set_aside`) a copy [`set_aside`] kept of one. A drive's id may hold `-` and `.`, so this strips the fixed ends, never splits.
pub(crate) fn drives_with_a(data_dir: &Path, prefix: &str, set_aside: bool) -> std::io::Result<Vec<VolumeId>> {
    let entries = match cmdr_fs::dir_read::read_dir(data_dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut drives: Vec<VolumeId> = Vec::new();
    for entry in entries {
        let name = entry?.file_name();
        let Some(name) = name.to_str() else { continue };
        let db_name = match name.rsplit_once(UNSOUND) {
            Some((db_name, _)) if set_aside => db_name,
            Some(_) => continue,
            None => name
                .strip_suffix("-wal")
                .or_else(|| name.strip_suffix("-shm"))
                .unwrap_or(name),
        };
        let id = db_name
            .strip_prefix(prefix)
            .and_then(|rest| rest.strip_suffix(".db"))
            .map(VolumeId::from_wire);
        if let Some(id) = id.filter(|id| !drives.contains(id)) {
            drives.push(id);
        }
    }
    Ok(drives)
}

/// Open (or create) the visits file at `db` for writing, creating its folder.
///
/// A file SQLite says isn't a sound database is set aside and a fresh one started
/// ([`or_afresh`]).
pub(crate) fn open_for_writing(db: &Path) -> Result<Connection, VisitStoreError> {
    or_afresh(db, || try_open_for_writing(db))
}

/// Add `visits` to the file at `db`, by path, in one transaction. `Ok` means they're on disk.
///
/// Damage inside the table shows only here, after a clean open, so it sets the file aside
/// here too: a file that refuses every write would lose every later visit.
pub(crate) fn add(db: &Path, visits: &HashMap<String, Visits>) -> Result<(), VisitStoreError> {
    or_afresh(db, || {
        let mut conn = try_open_for_writing(db)?;
        let tx = conn.transaction()?;
        for (path, visits) in visits {
            bump(&tx, path, *visits)?;
        }
        Ok(tx.commit()?)
    })
}

/// Do `work` on the file at `db`; when SQLite says that file isn't a sound database, set
/// it aside and do it once more, on a fresh one.
///
/// Every other failure comes back, so a passing problem (a full disk, a permission, a file
/// another program holds) never costs the history.
fn or_afresh<T>(db: &Path, work: impl Fn() -> Result<T, VisitStoreError>) -> Result<T, VisitStoreError> {
    match work() {
        Err(e) if e.is_corruption() => {
            log::warn!(
                target: "visits",
                "{} isn't a sound database ({e}); setting it aside and starting afresh",
                cmdr_fs::log_private::LogPrivate::file_path(db)
            );
            set_aside(db)?;
            work()
        }
        outcome => outcome,
    }
}

fn try_open_for_writing(db: &Path) -> Result<Connection, VisitStoreError> {
    if let Some(parent) = db.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let conn = sqlite_util::open(db)?;
    // `FULL`, and `F_FULLFSYNC` on macOS, where a plain `fsync` stops at the drive's own
    // cache. Each save folds the log in and deletes it, so without them a power cut could
    // keep the delete and lose the pages: the whole file, not one visit.
    conn.execute_batch(
        "PRAGMA auto_vacuum = INCREMENTAL;
         PRAGMA journal_mode = WAL;
         PRAGMA busy_timeout = 5000;
         PRAGMA synchronous = FULL;
         PRAGMA fullfsync = ON;
         PRAGMA checkpoint_fullfsync = ON;",
    )?;
    sqlite_util::apply_page_cache(&conn, false)?;
    conn.execute_batch(CREATE_TABLES)?;
    conn.execute(
        "INSERT OR IGNORE INTO meta (key, value) VALUES ('schema_version', ?1)",
        rusqlite::params![SCHEMA_VERSION],
    )?;
    Ok(conn)
}

/// Add `visits` to a path's visit count and set its last-visit timestamp.
pub(crate) fn bump(conn: &Connection, path: &str, visits: Visits) -> Result<(), VisitStoreError> {
    conn.execute(
        "INSERT INTO visits (path_folded, path, visit_count, last_visit_secs) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(path_folded) DO UPDATE SET
             visit_count = visit_count + excluded.visit_count, last_visit_secs = excluded.last_visit_secs",
        rusqlite::params![
            normalize_for_comparison(path),
            path,
            visits.count,
            visits.at_secs as i64
        ],
    )?;
    Ok(())
}

/// Every folder's visit count and last visit (Unix seconds) by verbatim path. Empty when
/// there's no file.
pub(crate) fn read_visits(db: &Path) -> Result<HashMap<String, (u32, u64)>, VisitStoreError> {
    if !db.try_exists()? {
        return Ok(HashMap::new());
    }
    let conn = sqlite_util::open_read_only(db)?;
    conn.execute_batch("PRAGMA busy_timeout = 5000;")?;
    sqlite_util::apply_page_cache(&conn, true)?;
    let mut stmt = conn.prepare("SELECT path, visit_count, last_visit_secs FROM visits")?;
    let rows = stmt.query_map([], |row| {
        let visits = (row.get::<_, i64>(1)? as u32, row.get::<_, i64>(2)?.max(0) as u64);
        Ok((row.get(0)?, visits))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Delete the row keyed `path_folded` from the file at `db`, and what the ledger says older
/// files contributed to it. Rows and no more, so every build that opens the file still can.
/// Creates no file.
pub(crate) fn forget(db: &Path, path_folded: &str) -> Result<(), VisitStoreError> {
    if !db.try_exists()? {
        return Ok(());
    }
    or_afresh(db, || {
        let mut conn = try_open_for_writing(db)?;
        // Without it the path stays readable in the file's free space.
        conn.execute_batch("PRAGMA secure_delete = ON;")?;
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM visits WHERE path_folded = ?1", [path_folded])?;
        tx.execute("DELETE FROM split_rows WHERE path_folded = ?1", [path_folded])?;
        Ok(tx.commit()?)
    })
}

/// Rename the unsound database at `db` out of the way, its log with it, so what's left
/// of it is never thrown away: `{name}.unsound-{n}`.
///
/// The log goes first: a crash in between leaves the database to be set aside again,
/// while a log left behind would be replayed onto the fresh one.
pub(crate) fn set_aside(db: &Path) -> std::io::Result<()> {
    let named = |suffix: String| {
        let mut name = db.as_os_str().to_owned();
        name.push(suffix);
        cmdr_fs::native_text::os_path_buf(name)
    };
    let mut n = 1;
    let kept = loop {
        let candidate = named(format!("{UNSOUND}{n}"));
        if sqlite_util::database_files(&candidate)
            .iter()
            .all(|file| matches!(file.try_exists(), Ok(false)))
        {
            break candidate;
        }
        n += 1;
        if n > 1_000 {
            return Err(std::io::Error::other(
                "no free name to set an unsound database aside under",
            ));
        }
    };
    let [_, wal, _] = sqlite_util::database_files(db);
    let [_, kept_wal, _] = sqlite_util::database_files(&kept);
    match std::fs::rename(&wal, &kept_wal) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    sqlite_util::delete_sidecars(db)?;
    std::fs::rename(db, &kept)
}

/// Delete `volume_id`'s visits file with its sidecars, and what was set aside of it.
pub(crate) fn delete_all_of(data_dir: &Path, volume_id: &VolumeId) -> Result<(), VisitStoreError> {
    let db = path_of(data_dir, volume_id);
    let own = sqlite_util::delete_database(&db);
    let aside = delete_set_aside(&db);
    Ok(own.and(aside)?)
}

/// Give the visits in `from`'s file to `to`'s, and delete `from`'s.
///
/// A rename when `to` has none, so a crash leaves them under one of the two. Otherwise they're
/// added first and deleted after: a crash in between leaves `from`'s file behind, which nothing
/// adds again.
pub(crate) fn hand_over(data_dir: &Path, from: &VolumeId, to: &VolumeId) -> Result<(), VisitStoreError> {
    let (old, new) = (path_of(data_dir, from), path_of(data_dir, to));
    if old.try_exists()? {
        if new.try_exists()? {
            add_history(&new, &read_visits(&old)?)?;
        } else {
            // Folds the log in, so the database alone is the whole file.
            drop(open_for_writing(&old)?);
            sqlite_util::delete_sidecars(&new)?;
            std::fs::rename(&old, &new)?;
        }
    }
    delete_all_of(data_dir, from)
}

/// Add another file's rows to the file at `db`, in one transaction, keeping each folder's later
/// last visit.
fn add_history(db: &Path, visits: &HashMap<String, (u32, u64)>) -> Result<(), VisitStoreError> {
    or_afresh(db, || {
        let mut conn = try_open_for_writing(db)?;
        let tx = conn.transaction()?;
        for (path, (count, at_secs)) in visits {
            tx.execute(
                "INSERT INTO visits (path_folded, path, visit_count, last_visit_secs) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(path_folded) DO UPDATE SET
                     visit_count = visit_count + excluded.visit_count,
                     last_visit_secs = max(last_visit_secs, excluded.last_visit_secs)",
                rusqlite::params![normalize_for_comparison(path), path, count, *at_secs as i64],
            )?;
        }
        Ok(tx.commit()?)
    })
}

/// Delete every copy of the database at `db` that [`set_aside`] kept.
pub(crate) fn delete_set_aside(db: &Path) -> std::io::Result<()> {
    let (Some(dir), Some(name)) = (db.parent(), db.file_name().and_then(|name| name.to_str())) else {
        return Ok(());
    };
    let prefix = format!("{name}{UNSOUND}");
    let entries = match cmdr_fs::dir_read::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let mut outcome = Ok(());
    for entry in entries {
        let entry = entry?;
        if entry.file_name().to_str().is_some_and(|name| name.starts_with(&prefix)) {
            outcome = outcome.and(std::fs::remove_file(entry.path()));
        }
    }
    outcome
}

/// Every visit row in the file at `db`, as `(path, count, last_visit_secs)` by path.
#[cfg(test)]
pub(crate) fn all_visits(db: &Path) -> Vec<(String, u64, u64)> {
    let conn = open_for_writing(db).expect("open visits");
    let mut stmt = conn
        .prepare("SELECT path, visit_count, last_visit_secs FROM visits ORDER BY path")
        .expect("prepare");
    stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)? as u64,
            r.get::<_, i64>(2)? as u64,
        ))
    })
    .expect("query")
    .map(|row| row.expect("row"))
    .collect()
}
