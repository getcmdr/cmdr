//! Moving the visits an older build kept inside its importance store into each
//! drive's own file, once per drive, in the background right after launch.
//!
//! Builds before 0.59.0 kept folder weights AND visits in one `importance-{id}.db` in
//! the data dir. The index keeps its weights elsewhere now and rebuilds them on its
//! next full pass, so only the visits move, and then the old file is deleted.
//!
//! **Crash-safe at every point, and never counts a visit twice.** Per drive:
//!
//! 1. Stamp a random token into the OLD file's `meta`, unless it has one.
//! 2. In ONE transaction on the NEW file: merge the old rows in, record the token
//!    in `split_from`, and record in `split_rows` how much of each row this token
//!    has contributed. Both files sync fully (`F_FULLFSYNC`), the new file's WAL is
//!    folded in, and its folder entry is synced, all BEFORE step 3.
//! 3. Fold the old file's WAL in, close it, and delete it.
//!
//! A crash before step 2 commits redoes the copy; after it, the re-run finds the
//! ledger says everything is accounted for, adds nothing, and deletes.
//!
//! **How a row merges**, which is what keeps the round trips honest:
//!
//! - **A token already in the ledger** (a re-run, an older build that kept writing
//!   into a file whose delete failed, a restored copy taken after the stamp): adds
//!   only what the row has beyond what that token contributed.
//! - **A new token, a row last visited at or before the latest move AND no more
//!   visited than an earlier file's ledger says it was**: history the visits file
//!   already holds (Time Machine restored a copy of the old store from before its
//!   move). Merged by `max`, so it adds nothing it already has.
//! - **Any other row of a new token**: visits recorded since, by an older build
//!   that started a fresh combined file. Added. The ledger test is what keeps a
//!   clock set back after a move from dropping those: wall clock alone isn't
//!   trusted.
//!
//! The other cases, per drive:
//!
//! - **The old file isn't a sound database**: set aside under a name no build opens
//!   (`file::set_aside`), since it may still hold visits. Only damage found in the OLD
//!   file counts: damage in the new one leaves the old one whole.
//! - **It has no `visits` table**: when the index keeps its caches elsewhere it's a
//!   stray and is deleted; when they share this folder it's this build's own weights
//!   store and is left alone.
//! - **Anything else goes wrong** (a full disk, a permission): left where it is
//!   with the reason, for the next launch. Until then the index refuses to recreate or
//!   delete it (`cmdr_index`'s `volume_files::holds_visit_rows`).

use std::path::{Path, PathBuf};

use cmdr_fs::name_fold::normalize_for_comparison;
use cmdr_fs::sqlite_util;
use cmdr_fs::volume::VolumeId;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};

use crate::{VisitStoreError, file};

/// The old file's `meta` key for the token step 1 stamps.
const SPLIT_TOKEN_KEY: &str = "visits_split_token";

/// What [`move_visits`] did, drive by drive.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Moved {
    /// Drives whose visits moved to their own file, with how many rows changed
    /// the visits file (0 when an earlier, interrupted run had already copied them).
    pub(crate) moved: Vec<(VolumeId, u64)>,
    /// Drives whose old file held no visits and was deleted: a stray, or only
    /// sidecars left by an interrupted delete.
    pub(crate) discarded: Vec<VolumeId>,
    /// Drives whose old file was damaged and is set aside.
    pub(crate) set_aside: Vec<VolumeId>,
    /// Drives whose old file stays until the next launch, with why.
    pub(crate) left: Vec<(VolumeId, String)>,
}

impl Moved {
    /// One line for what moved, one per drive that has to wait.
    pub(crate) fn log(&self) {
        if !self.moved.is_empty() || !self.discarded.is_empty() || !self.set_aside.is_empty() {
            let rows: u64 = self.moved.iter().map(|(_, rows)| rows).sum();
            log::info!(
                target: "visits",
                "moved older visits over: {} moved ({}), {} discarded, {} damaged and set aside",
                self.moved.len(),
                cmdr_fs::pluralize::pluralize(rows, "row"),
                self.discarded.len(),
                self.set_aside.len()
            );
        }
        for (volume_id, why) in &self.left {
            log::warn!(target: "visits", "the older visits of '{volume_id}' stay where they are until the next launch: {why}");
        }
    }
}

/// The combined store an older build kept for `volume_id` in `data_dir`.
fn combined_store(data_dir: &Path, volume_id: &VolumeId) -> PathBuf {
    data_dir.join(format!("importance-{volume_id}.db"))
}

/// Every drive with a combined store in `data_dir`, or a sidecar whose database is
/// gone. A drive's id may hold `-` and `.`, so this strips the fixed ends, never splits.
fn drives_with_a_combined_store(data_dir: &Path) -> Vec<VolumeId> {
    let Ok(entries) = cmdr_fs::dir_read::read_dir(data_dir) else {
        return Vec::new();
    };
    let mut drives: Vec<VolumeId> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let db_name = name
            .strip_suffix("-wal")
            .or_else(|| name.strip_suffix("-shm"))
            .unwrap_or(name);
        let Some(id) = db_name
            .strip_prefix("importance-")
            .and_then(|rest| rest.strip_suffix(".db"))
        else {
            continue;
        };
        let id = VolumeId::from_wire(id);
        if !drives.contains(&id) {
            drives.push(id);
        }
    }
    drives
}

/// Delete `volume_id`'s combined store if one is still here with visits in it, and any
/// damaged one set aside: the half of forgetting a drive that keeps the next move from
/// bringing its history back.
pub(crate) fn delete_combined_store(data_dir: &Path, volume_id: &VolumeId) -> Result<(), VisitStoreError> {
    let db = combined_store(data_dir, volume_id);
    let aside = file::delete_set_aside(&db);
    let goes = db.try_exists()?
        && match open_old(&db) {
            // Without a `visits` table it's the index's own weights, in a host with one folder.
            Ok(visits) => visits.is_some(),
            // Nobody can tell what a damaged one holds, and the person asked.
            Err(e) if e.is_corruption() => true,
            Err(e) => return Err(e),
        };
    if goes {
        sqlite_util::delete_database(&db)?;
    }
    Ok(aside?)
}

/// Delete the visits to the folder keyed `path_folded` from `volume_id`'s combined store, if
/// one is still here: the half of forgetting a folder that keeps the next move from bringing
/// them back. A damaged store is left to the next move, which sets it aside unread.
pub(crate) fn forget_in_combined_store(
    data_dir: &Path,
    volume_id: &VolumeId,
    path_folded: &str,
) -> Result<(), VisitStoreError> {
    let db = combined_store(data_dir, volume_id);
    if !db.try_exists()? {
        return Ok(());
    }
    let mut conn = match open_old(&db) {
        Ok(Some(conn)) => conn,
        Ok(None) => return Ok(()),
        Err(e) if e.is_corruption() => return Ok(()),
        Err(e) => return Err(e),
    };
    conn.execute_batch("PRAGMA secure_delete = ON;")?;
    let tx = conn.transaction()?;
    // By the verbatim path, which every schema had (as `read_old_visits`).
    for (path, _, _) in read_old_visits(&tx)? {
        if normalize_for_comparison(&path) == path_folded {
            tx.execute("DELETE FROM visits WHERE path = ?1", [path])?;
        }
    }
    Ok(tx.commit()?)
}

/// Move the visits out of every older build's combined store in `data_dir`.
/// `index_shares_the_dir`: this build's index keeps its caches there too.
pub(crate) fn move_visits(data_dir: &Path, index_shares_the_dir: bool) -> Moved {
    let mut report = Moved::default();
    for volume_id in drives_with_a_combined_store(data_dir) {
        match move_one(data_dir, index_shares_the_dir, &volume_id) {
            Outcome::Moved(rows) => report.moved.push((volume_id, rows)),
            Outcome::Current => {}
            Outcome::Discarded => report.discarded.push(volume_id),
            Outcome::SetAside => report.set_aside.push(volume_id),
            Outcome::Left(why) => report.left.push((volume_id, why)),
        }
    }
    report
}

enum Outcome {
    /// The visits moved over; this many rows changed the visits file this run.
    Moved(u64),
    /// This build's own weights store, in a host that keeps one folder.
    Current,
    Discarded,
    SetAside,
    Left(String),
}

/// Which file a copy failed on, which decides whether the OLD file is damaged.
#[derive(Debug)]
enum CopyError {
    Old(VisitStoreError),
    New(VisitStoreError),
}

fn move_one(data_dir: &Path, index_shares_the_dir: bool, volume_id: &VolumeId) -> Outcome {
    let old_db = combined_store(data_dir, volume_id);
    match old_db.try_exists() {
        Ok(true) => {}
        // Sidecars an interrupted delete left. They belong to no database, and in a
        // one-folder host SQLite would replay a stray `-wal` onto the weights store
        // created at this path next.
        Ok(false) => {
            return match sqlite_util::delete_sidecars(&old_db) {
                Ok(()) => Outcome::Discarded,
                Err(e) => Outcome::Left(format!("can't delete the old sidecars: {e}")),
            };
        }
        // ❌ Never taken for "gone": the sidecars may hold the only copy of its visits.
        Err(e) => return Outcome::Left(format!("can't look at the old store: {e}")),
    }

    let old = match open_old(&old_db) {
        Ok(Some(conn)) => conn,
        Ok(None) if index_shares_the_dir => return Outcome::Current,
        Ok(None) => return discard(&old_db),
        Err(e) if e.is_corruption() => return keep_a_damaged_one(&old_db, volume_id, &e),
        Err(e) => return Outcome::Left(format!("can't read the old store: {e}")),
    };

    let new_db = file::path_of(data_dir, volume_id);
    let copied = match copy_visits(&old, &new_db, now_secs()) {
        Ok(copied) => copied,
        Err(CopyError::Old(e)) if e.is_corruption() => {
            drop(old);
            return keep_a_damaged_one(&old_db, volume_id, &e);
        }
        Err(CopyError::Old(e)) => return Outcome::Left(format!("can't read the old visits: {e}")),
        Err(CopyError::New(e)) => return Outcome::Left(format!("can't write the new visits file: {e}")),
    };

    if let Err(why) = fold_the_wal_in_and_close(old) {
        return Outcome::Left(why);
    }
    match sqlite_util::delete_database(&old_db) {
        Ok(()) => Outcome::Moved(copied),
        Err(e) => Outcome::Left(format!("can't delete the old store: {e}")),
    }
}

/// Set a damaged old store aside: it may still hold visits somebody could dig out.
fn keep_a_damaged_one(old_db: &Path, volume_id: &VolumeId, why: &VisitStoreError) -> Outcome {
    log::warn!(target: "visits", "the older visits of '{volume_id}' can't be read ({why}); setting the file aside");
    match file::set_aside(old_db) {
        Ok(()) => Outcome::SetAside,
        Err(e) => Outcome::Left(format!("can't set the damaged store aside: {e}")),
    }
}

/// Every write here must be on disk before the old file goes: a full sync per
/// commit, and `F_FULLFSYNC` on macOS, where a plain `fsync` stops at the drive's
/// cache.
fn sync_fully(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch("PRAGMA synchronous = FULL; PRAGMA fullfsync = ON; PRAGMA checkpoint_fullfsync = ON;")
}

/// Open the old file, or `None` when it has no `visits` table (nothing to move).
fn open_old(old_db: &Path) -> Result<Option<Connection>, VisitStoreError> {
    let conn = sqlite_util::open(old_db)?;
    // An older schema may still name the collation in a column definition.
    conn.create_collation("platform_case", cmdr_fs::name_fold::compare_for_comparison)?;
    conn.execute_batch("PRAGMA busy_timeout = 5000;")?;
    sync_fully(&conn)?;
    let has_visits: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'visits')",
        [],
        |row| row.get(0),
    )?;
    Ok(has_visits.then_some(conn))
}

/// Steps 1 and 2: stamp the old file's token, then merge its rows into the new
/// file under the ledger (module docs § How a row merges), durably. Returns how
/// many rows changed the visits file.
fn copy_visits(old: &Connection, new_db: &Path, now_secs: i64) -> Result<u64, CopyError> {
    let token = stamp_token(old).map_err(CopyError::Old)?;
    let rows = read_old_visits(old).map_err(CopyError::Old)?;

    let mut new = file::open_for_writing(new_db).map_err(CopyError::New)?;
    let changed = merge_rows(&mut new, &token, &rows, now_secs).map_err(CopyError::New)?;
    // The commit is in the new WAL; fold it into the database file, then sync the
    // folder so the files' own entries survive a power loss too.
    let _ = new.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
    drop(new);
    sync_folder_of(new_db).map_err(|e| CopyError::New(e.into()))?;
    Ok(changed)
}

fn merge_rows(
    new: &mut Connection,
    token: &str,
    rows: &[(String, i64, i64)],
    now_secs: i64,
) -> Result<u64, VisitStoreError> {
    let tx = new.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let known = tx
        .query_row("SELECT 1 FROM split_from WHERE token = ?1", [token], |_| Ok(()))
        .optional()?
        .is_some();
    let latest_split: Option<i64> = tx.query_row("SELECT max(at_secs) FROM split_from", [], |row| row.get(0))?;
    let mut changed = 0;
    {
        let mut contributed =
            tx.prepare_cached("SELECT visit_count FROM split_rows WHERE token = ?1 AND path_folded = ?2")?;
        // The most any EARLIER file contributed for a path: what a restored copy of
        // one could at most carry again.
        let mut covered =
            tx.prepare_cached("SELECT max(visit_count) FROM split_rows WHERE path_folded = ?1 AND token != ?2")?;
        let mut add = tx.prepare_cached(
            "INSERT INTO visits (path_folded, path, visit_count, last_visit_secs) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(path_folded) DO UPDATE SET
                 visit_count = visit_count + excluded.visit_count,
                 last_visit_secs = max(last_visit_secs, excluded.last_visit_secs)",
        )?;
        let mut keep_the_larger = tx.prepare_cached(
            "INSERT INTO visits (path_folded, path, visit_count, last_visit_secs) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(path_folded) DO UPDATE SET
                 visit_count = max(visit_count, excluded.visit_count),
                 last_visit_secs = max(last_visit_secs, excluded.last_visit_secs)
             WHERE excluded.visit_count > visit_count OR excluded.last_visit_secs > last_visit_secs",
        )?;
        let mut account = tx.prepare_cached(
            "INSERT INTO split_rows (token, path_folded, visit_count) VALUES (?1, ?2, ?3)
             ON CONFLICT(token, path_folded) DO UPDATE SET visit_count = max(visit_count, excluded.visit_count)",
        )?;
        for (path, count, last) in rows {
            let folded = normalize_for_comparison(path);
            let written = if known {
                let already: i64 = contributed
                    .query_row(rusqlite::params![token, folded], |row| row.get(0))
                    .optional()?
                    .unwrap_or(0);
                let extra = count - already;
                if extra > 0 {
                    add.execute(rusqlite::params![folded, path, extra, last])?
                } else {
                    0
                }
            } else if latest_split.is_some_and(|at| *last <= at)
                && covered
                    .query_row(rusqlite::params![folded, token], |row| row.get::<_, Option<i64>>(0))?
                    .is_some_and(|seen| seen >= *count)
            {
                keep_the_larger.execute(rusqlite::params![folded, path, count, last])?
            } else {
                add.execute(rusqlite::params![folded, path, count, last])?
            };
            changed += written as u64;
            account.execute(rusqlite::params![token, folded, count])?;
        }
    }
    tx.execute(
        "INSERT OR IGNORE INTO split_from (token, rows, at_secs) VALUES (?1, ?2, ?3)",
        rusqlite::params![token, rows.len() as i64, now_secs],
    )?;
    tx.commit()?;
    Ok(changed)
}

/// Sync `file`'s folder, so a file created in it survives a power loss. Through
/// `open_dir_to_sync`: a plain `File::open` of a folder is `Access is denied` on
/// Windows, which failed every split there.
fn sync_folder_of(file: &Path) -> std::io::Result<()> {
    match file.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => cmdr_fs::durable::open_dir_to_sync(dir)?.sync_all(),
        _ => Ok(()),
    }
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// The old file's split token, stamping a fresh one if it has none.
fn stamp_token(old: &Connection) -> Result<String, VisitStoreError> {
    old.execute_batch("CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);")?;
    old.execute(
        "INSERT OR IGNORE INTO meta (key, value) VALUES (?1, lower(hex(randomblob(16))))",
        [SPLIT_TOKEN_KEY],
    )?;
    Ok(
        old.query_row("SELECT value FROM meta WHERE key = ?1", [SPLIT_TOKEN_KEY], |row| {
            row.get(0)
        })?,
    )
}

/// Every row of the old `visits` table, as `(path, count, last_visit_secs)`. Read
/// by the verbatim `path`, which every schema had, and folded again on the way
/// in, so an older file's key shape doesn't matter.
fn read_old_visits(old: &Connection) -> Result<Vec<(String, i64, i64)>, VisitStoreError> {
    let mut stmt = old.prepare("SELECT path, visit_count, last_visit_secs FROM visits")?;
    let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// Checkpoint every frame of the old WAL into its database, then close, which
/// deletes the emptied sidecars. After this the delete can't strand a log with
/// commits in it, whichever of the three unlinks a crash interrupts.
fn fold_the_wal_in_and_close(old: Connection) -> Result<(), String> {
    let (busy, _, _): (i64, i64, i64) = old
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .map_err(|e| format!("can't checkpoint the old store: {e}"))?;
    drop(old);
    if busy != 0 {
        return Err("the old store is in use by another process".to_string());
    }
    Ok(())
}

fn discard(old_db: &Path) -> Outcome {
    match sqlite_util::delete_database(old_db) {
        Ok(()) => Outcome::Discarded,
        Err(e) => Outcome::Left(format!("can't delete the old store: {e}")),
    }
}

#[cfg(test)]
#[path = "older_builds_tests.rs"]
mod tests;
