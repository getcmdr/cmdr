//! Reading every file's Finder tags after the scan, in a pass of its own.
//!
//! A scan writes rows without tags, because asking each file for them would slow it by up to half
//! (`docs/notes/finder-tags-in-the-index-2026-12-24.md`). This pass goes over the rows in id order
//! afterwards, at low priority, and remembers how far it came (`store::TagProgress`), so a quit or an
//! unplugged drive costs it at most one batch. It sleeps until the writer says rows are waiting.
//!
//! What a watcher sees never waits for it: a live change carries the file's tags itself.

use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::entry::TagRef;
use cmdr_fs::finder_tags;
use cmdr_fs::thread_qos::{QosClass, set_current_thread_qos};
use rusqlite::Connection;

use crate::indexing::IndexPathSpace;
use crate::indexing::hold::{HoldKind, VolumeWork};
use crate::indexing::host::{policy, runtime};
use crate::indexing::paths::app_text;
use crate::indexing::paths::path_space::join_volume_relative;
use crate::indexing::store::{FoundTags, IndexStore, IndexStoreError, RESCAN_IN_PLACE_KEY, TagRow};
use crate::indexing::writer::{IndexWriter, TagBatch, WriteMessage};

/// Rows per batch: what a stop throws away, and how long the pass reads between looks at who else
/// wants the drive (about 10 ms).
const BATCH_ROWS: usize = 1_000;

/// The rest after each batch while somebody is browsing the volume or a transfer runs on it. A
/// slower pass, never a stopped one.
const REST_WHILE_BUSY: Duration = Duration::from_millis(100);

/// How long the volume must be quiet to count as nobody's.
const QUIET_AFTER: Duration = Duration::from_secs(2);

/// How long to leave a pass that couldn't get anywhere (another transaction holds the writer, or
/// the drive isn't listed) before looking again.
const RETRY_AFTER: Duration = Duration::from_secs(5);

/// Folder paths kept between rows. Siblings mostly sit together, so this only bounds memory.
const MAX_CACHED_FOLDERS: usize = 4_096;

/// How often a row is asked again after its tags were stored. One round is the rule; the bound is for
/// a file whose tags never stop changing.
const MAX_SETTLE_ROUNDS: usize = 5;

/// How one run of the pass ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PassEnd {
    /// Every row has its tags.
    AllRead,
    /// No completed scan to go over yet, or a rescan is rewriting the rows.
    NotYet,
    /// The volume's work was stopped.
    Stopped,
    /// Nothing moved, or the drive isn't there. Worth another look later.
    Stuck,
}

/// Start this volume's tag pass: a task that sleeps while nothing is owed and ends with `work`.
/// Does nothing where files carry no Finder tags.
pub(super) fn start(writer: &IndexWriter, space: IndexPathSpace, volume: &VolumeWork) {
    if !finder_tags::HOST_HAS_FINDER_TAGS {
        return;
    }
    let work = volume.child(HoldKind::TagPass);
    let writer = writer.clone();
    runtime::spawn(async move {
        let owed = Arc::clone(writer.tags_owed());
        while !work.cancel.is_cancelled() {
            let end = run_on_a_thread(&writer, &space, &work).await;
            tokio::select! {
                () = work.cancel.cancelled() => return,
                () = owed.notified(), if end != PassEnd::Stuck => {}
                () = tokio::time::sleep(RETRY_AFTER), if end == PassEnd::Stuck => {}
            }
        }
    });
}

/// One run on a thread of its own, so its low priority and its no-downloads rule end with it.
async fn run_on_a_thread(writer: &IndexWriter, space: &IndexPathSpace, work: &VolumeWork) -> PassEnd {
    let (done, ended) = tokio::sync::oneshot::channel();
    let (writer, space, work) = (writer.clone(), space.clone(), work.clone());
    let spawned = std::thread::Builder::new().name("index-tags".into()).spawn(move || {
        set_current_thread_qos(QosClass::Utility);
        // ❗ A background pass must never make a cloud provider download a file (#2421).
        let end = cmdr_fs::cloud_files::without_downloads(|| {
            run(&writer, &space, &work, &finder_tags::try_read_tags, &|| {
                rest_while_busy(&work)
            })
        });
        let _ = done.send(end.unwrap_or(PassEnd::Stuck));
    });
    match spawned {
        Ok(_) => ended.await.unwrap_or(PassEnd::Stuck),
        Err(_) => PassEnd::Stuck,
    }
}

/// Stand aside for a moment when somebody is using the volume.
fn rest_while_busy(work: &VolumeWork) {
    let clearance = policy::current().clearance(work.volume_id(), QUIET_AFTER);
    if !clearance.volume_idle || clearance.transfer_active {
        std::thread::sleep(REST_WHILE_BUSY);
    }
}

type ReadTags<'a> = &'a dyn Fn(&Path) -> io::Result<Vec<TagRef>>;

fn run(
    writer: &IndexWriter,
    space: &IndexPathSpace,
    work: &VolumeWork,
    read_tags: ReadTags<'_>,
    between_batches: &dyn Fn(),
) -> PassEnd {
    match go_over_the_rows(writer, space, work, read_tags, between_batches) {
        Ok(end) => end,
        Err(e) => {
            log::debug!("Tag pass on '{}' stopped short: {e}", work.volume_id());
            PassEnd::Stuck
        }
    }
}

fn go_over_the_rows(
    writer: &IndexWriter,
    space: &IndexPathSpace,
    work: &VolumeWork,
    read_tags: ReadTags<'_>,
    between_batches: &dyn Fn(),
) -> Result<PassEnd, IndexStoreError> {
    let conn = IndexStore::open_read_connection(&writer.db_path())?;
    let mut reader = Reader {
        space,
        work,
        read_tags,
        folders: HashMap::new(),
        missing: Vec::new(),
    };
    let started = std::time::Instant::now();
    let mut rows_read: u64 = 0;
    let mut sent_under = None;
    loop {
        if work.cancel.is_cancelled() {
            return Ok(PassEnd::Stopped);
        }
        // One snapshot for the progress and the rows it speaks for, so a truncate in between can't
        // pair this scan's progress with another's ids.
        let snapshot = conn.unchecked_transaction()?;
        let read_under = IndexStore::tag_progress(&snapshot)?;
        let Some(from) = read_under.unread_from else {
            break;
        };
        if IndexStore::get_meta(&snapshot, "scan_completed_at")?.is_none()
            || IndexStore::get_meta(&snapshot, RESCAN_IN_PLACE_KEY)?.is_some()
        {
            return Ok(PassEnd::NotYet);
        }
        if sent_under == Some(read_under) {
            return Ok(PassEnd::Stuck);
        }
        let rows = IndexStore::rows_to_read_tags_for(&snapshot, from, BATCH_ROWS)?;
        let next = rows.last().map_or(from, |row| row.id + 1);
        rows_read += rows.len() as u64;
        let found = reader.read(&snapshot, rows)?;
        // Ends the snapshot: a long reader keeps the WAL from being cut back.
        drop(snapshot);
        let Some(found) = found else {
            return Ok(PassEnd::Stopped);
        };
        // ⚠️ AFTER the reads: a drive that left mid-batch answered "gone" for files that are fine,
        // and the batch would move past them.
        if !work.drive_is_listed() {
            return Ok(PassEnd::Stuck);
        }
        let changed: Vec<i64> = found.iter().map(|found| found.row.id).collect();
        writer.send(WriteMessage::StoreTagBatch(TagBatch {
            read_under,
            next,
            found,
        }))?;
        sent_under = Some(read_under);
        writer.flush_blocking()?;
        reader.settle(&conn, writer, changed)?;
        between_batches();
    }
    reader.look_again_for_the_missing(&conn, writer)?;
    if rows_read > 0 {
        log::info!(
            "Tag pass on '{}': went over {} in {:.1} s",
            work.volume_id(),
            cmdr_fs::pluralize::pluralize_with(rows_read, "entry", "entries"),
            started.elapsed().as_secs_f64(),
        );
    }
    Ok(PassEnd::AllRead)
}

struct Reader<'a> {
    space: &'a IndexPathSpace,
    work: &'a VolumeWork,
    read_tags: ReadTags<'a>,
    /// Folder id to its index-relative path.
    folders: HashMap<i64, String>,
    /// Rows whose path wasn't there: deleted, or moved by a rename the index hasn't heard of yet.
    missing: Vec<i64>,
}

impl Reader<'_> {
    /// The rows whose tags on disk differ from the stored ones, or `None` when the work was stopped.
    fn read(&mut self, conn: &Connection, rows: Vec<TagRow>) -> Result<Option<Vec<FoundTags>>, IndexStoreError> {
        let mut found = Vec::new();
        for row in rows {
            if self.work.cancel.is_cancelled() {
                return Ok(None);
            }
            match self.read_one(conn, &row)? {
                Ok(tags) => found.extend(changed(row, tags)),
                Err(e) if is_missing(&e) => self.missing.push(row.id),
                // Unreadable, or only in the cloud: what the row says stands.
                Err(_) => {}
            }
        }
        Ok(Some(found))
    }

    fn read_one(&mut self, conn: &Connection, row: &TagRow) -> Result<io::Result<Vec<TagRef>>, IndexStoreError> {
        if self.folders.len() >= MAX_CACHED_FOLDERS {
            self.folders.clear();
        }
        let folder = match self.folders.entry(row.parent_id) {
            std::collections::hash_map::Entry::Occupied(known) => known.into_mut(),
            std::collections::hash_map::Entry::Vacant(new) => {
                new.insert(IndexStore::reconstruct_path(conn, row.parent_id)?)
            }
        };
        let relative = format!("{}/{}", folder.trim_end_matches('/'), row.name);
        let absolute = join_volume_relative(&self.space.volume_root_string(), &relative);
        Ok(match app_text::local_path(&absolute) {
            Some(path) => (self.read_tags)(&path),
            None => Err(io::ErrorKind::InvalidFilename.into()),
        })
    }

    /// Ask once more, by id, for the rows whose path wasn't there. A folder renamed under the pass
    /// has its new name in the index by now, and its files kept their ids.
    fn look_again_for_the_missing(&mut self, conn: &Connection, writer: &IndexWriter) -> Result<(), IndexStoreError> {
        self.folders.clear();
        let missing = std::mem::take(&mut self.missing);
        self.settle(conn, writer, missing)
    }

    /// Bring rows in line with the disk, asking again after each write until the two agree.
    ///
    /// ⚠️ A tag cleared between a read and its store leaves no trace in the row: it had none before
    /// and has none after, so the stale tag goes in. The disk is the only one who knows.
    fn settle(&mut self, conn: &Connection, writer: &IndexWriter, mut ids: Vec<i64>) -> Result<(), IndexStoreError> {
        for _round in 0..MAX_SETTLE_ROUNDS {
            let mut rewritten = Vec::new();
            for id in ids {
                if self.work.cancel.is_cancelled() {
                    return Ok(());
                }
                let Some(row) = IndexStore::row_to_read_tags_for(conn, id)? else {
                    continue;
                };
                match self.read_one(conn, &row)? {
                    Ok(tags) => {
                        if let Some(found) = changed(row, tags) {
                            writer.send(WriteMessage::SetEntryTags {
                                entry_id: id,
                                tags: found.tags,
                            })?;
                            rewritten.push(id);
                        }
                    }
                    Err(e) if is_missing(&e) => self.missing.push(id),
                    Err(_) => {}
                }
            }
            if rewritten.is_empty() {
                break;
            }
            writer.flush_blocking()?;
            ids = rewritten;
        }
        Ok(())
    }
}

fn changed(row: TagRow, tags: Vec<TagRef>) -> Option<FoundTags> {
    let stored = row.stored.as_deref().map(finder_tags::decode).unwrap_or_default();
    (stored != tags).then_some(FoundTags { row, tags })
}

fn is_missing(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory)
}

#[cfg(all(test, target_os = "macos"))]
mod bench;
#[cfg(all(test, unix))] // `/`-rooted paths, on a made-up disk
mod tests;
