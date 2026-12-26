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

use crate::VisitStoreError;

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

/// Open (or create) the visits file at `db` for writing, creating its folder.
///
/// A file SQLite says isn't a sound database is set aside and a fresh one started;
/// every other failure comes back, so a passing problem (a full disk, a permission)
/// never costs the history.
pub(crate) fn open_for_writing(db: &Path) -> Result<Connection, VisitStoreError> {
    match try_open_for_writing(db) {
        Err(e) if e.is_corruption() => {
            log::warn!(
                target: "visits",
                "{} isn't a sound database ({e}); setting it aside and starting afresh",
                cmdr_fs::log_private::LogPrivate::file_path(db)
            );
            set_aside(db)?;
            try_open_for_writing(db)
        }
        opened => opened,
    }
}

fn try_open_for_writing(db: &Path) -> Result<Connection, VisitStoreError> {
    if let Some(parent) = db.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let conn = sqlite_util::open(db)?;
    // `FULL` so a visit whose commit returned survives a power loss: one sync per
    // folder a person opens.
    conn.execute_batch(
        "PRAGMA auto_vacuum = INCREMENTAL;
         PRAGMA journal_mode = WAL;
         PRAGMA busy_timeout = 5000;
         PRAGMA synchronous = FULL;",
    )?;
    sqlite_util::apply_page_cache(&conn, false)?;
    conn.execute_batch(CREATE_TABLES)?;
    conn.execute(
        "INSERT OR IGNORE INTO meta (key, value) VALUES ('schema_version', ?1)",
        rusqlite::params![SCHEMA_VERSION],
    )?;
    Ok(conn)
}

/// Bump a path's visit count by one and set its last-visit timestamp.
pub(crate) fn bump(conn: &Connection, path: &str, at_secs: u64) -> Result<(), VisitStoreError> {
    conn.execute(
        "INSERT INTO visits (path_folded, path, visit_count, last_visit_secs) VALUES (?1, ?2, 1, ?3)
         ON CONFLICT(path_folded) DO UPDATE SET visit_count = visit_count + 1, last_visit_secs = ?3",
        rusqlite::params![normalize_for_comparison(path), path, at_secs as i64],
    )?;
    Ok(())
}

/// Every folder's visit count by verbatim path. Empty when there's no file.
pub(crate) fn read_counts(db: &Path) -> Result<HashMap<String, u32>, VisitStoreError> {
    if !db.try_exists()? {
        return Ok(HashMap::new());
    }
    let conn = sqlite_util::open_read_only(db)?;
    conn.execute_batch("PRAGMA busy_timeout = 5000;")?;
    sqlite_util::apply_page_cache(&conn, true)?;
    let mut stmt = conn.prepare("SELECT path, visit_count FROM visits")?;
    let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get::<_, i64>(1)? as u32)))?;
    Ok(rows.collect::<Result<_, _>>()?)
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
