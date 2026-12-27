//! Whether the originals are still there before an undo deletes what was made from them: a
//! copy's one (`DETAILS.md` § "A copy's original must still be there"), and everything a
//! compress packed (§ "A compress's originals must still be there").
//!
//! **Data-safety-critical.** Both removals are permanent, and only safe while the originals
//! make the copy or the archive redundant. So these answer "yes" only for an original SEEN
//! in place; any doubt keeps what the undo would have deleted.

use std::collections::HashMap;
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{BackendKind, Volume, VolumeError, VolumeId};

use super::super::store::originals::{OriginalRow, read_originals_page, read_originals_total};
use super::super::store::{OperationLogStoreError, RollbackUnit, UnitReader, open_read_connection};
use super::super::types::{EntryType, SkipReason};
use super::super::writer::OperationLogWriter;
use super::copy_links::LinksSinceCopy;
use super::live_roots::LiveRoots;
use super::target::removal_target;
use super::{ROLLBACK_PAGE, RollbackProgress, RollbackRunner, SnapshotVerdict, VolumeLookup, verify_snapshot};
use crate::types::OperationId;

/// Whether a copy's original is still where it was copied from (`unit.source_path`
/// on `unit.source_volume_id`), as the file that was copied: present, a file, and
/// the recorded size and date. Undoing a copy deletes it permanently, and "the copy is
/// redundant" only holds while the original does: copy photos off a card, delete
/// them there, and the copy is the only one left. Save the original again, even at the
/// same size, and the copy holds the only bytes from before (#2222).
///
/// `landed` is the copy as it is now, already verified against the row.
///
/// Fails safe on doubt: gone, a directory now, or a different size or date is
/// [`SkipReason::OriginalGone`]; a source volume that isn't registered, a stat that
/// errors for another reason, a size or a recorded date the backend can't report now, or a
/// `NotFound` for a path outside the volume's root (a narrowed remote place, see
/// `target::missing_item`) is [`SkipReason::UnverifiablePrecondition`]. An original that a
/// later logged operation moved elsewhere counts as gone too: the journal isn't consulted,
/// so a copy is only ever removed against an original seen in place.
///
/// A row that recorded no date ([`original_date`]) goes by when the copy started
/// ([`undated_original_stays`]). A link made since the copy that could lead either end to the
/// other keeps the copy as well ([`LinksSinceCopy`]).
pub(super) async fn original_stays(
    volumes: &dyn VolumeLookup,
    unit: &RollbackUnit,
    landed: &FileEntry,
    links: &mut LinksSinceCopy,
) -> Result<(), SkipReason> {
    let (volume, original) = stat_original(volumes, &unit.source_volume_id, &unit.source_path).await?;
    // A disk lists a link to a folder as both. It's the original only of a copy that is a link too.
    let is_copied_link = unit.size.is_none() && original.is_symlink && landed.is_symlink;
    if original.is_directory && !is_copied_link {
        return Err(SkipReason::OriginalGone);
    }
    let copy_modified = landed.modified_at;
    match (unit.size, original.size) {
        (None, _) => {}
        // A route's volume (an archive) may list an entry with no size (a bare `.gz`, a solid
        // stream), though the entry is there. Nothing about its content can be checked, so the
        // archive file itself must not have changed since the copy landed: its date no later than
        // the copy's. A replaced archive, or a date nobody can read, keeps the copy.
        (Some(_), None) if volume.routes_over_a_parent() => {
            archive_untouched_since(volumes, unit, &*volume, copy_modified).await?;
        }
        (Some(_), None) => return Err(SkipReason::UnverifiablePrecondition),
        (Some(recorded), Some(live)) if live as i64 == recorded => {}
        (Some(_), Some(_)) => return Err(SkipReason::OriginalGone),
    }
    match (original_date(volumes, unit, &*volume, &original), original.modified_at) {
        (None, live) => {
            undated_original_stays(volumes, unit, &*volume, live, copy_modified, links.copied_at()).await?;
        }
        (Some(_), None) => return Err(SkipReason::UnverifiablePrecondition),
        (Some(recorded), Some(live)) if live as i64 == recorded => {}
        (Some(_), Some(_)) => return Err(SkipReason::OriginalGone),
    }
    let Some(dest) = volumes.get(removal_target(unit).0) else {
        return Err(SkipReason::UnverifiablePrecondition);
    };
    links.keep_the_ends_apart(&*volume, &*dest, unit).await
}

/// [`original_stays`]' answer on the date for a row that recorded none, given the date the
/// original has now (`live`): written before schema v9, a link a volume copy landed, or an
/// original its backend never dated.
///
/// The copy's own time stands in: an original saved after `copied_at` isn't what was copied,
/// whatever its size. One with no date now either can't show an edit, so its copy stays, unless
/// it sits in an archive, whose own file shows it.
async fn undated_original_stays(
    volumes: &dyn VolumeLookup,
    unit: &RollbackUnit,
    volume: &dyn Volume,
    live: Option<u64>,
    copy_modified: Option<u64>,
    copied_at: i64,
) -> Result<(), SkipReason> {
    // A copied link: it holds a target, no bytes, and some stats date what it leads to.
    if unit.size.is_none() {
        return Ok(());
    }
    match live {
        Some(live) if live as i64 <= copied_at => Ok(()),
        Some(_) => Err(SkipReason::OriginalGone),
        None if volume.routes_over_a_parent() => archive_untouched_since(volumes, unit, volume, copy_modified).await,
        None => Err(SkipReason::UnverifiablePrecondition),
    }
}

/// The date `unit`'s original had when it was copied, as its row tells it: the original's own
/// (`source_mtime`, schema v9 on). A row from before says it only when both ends were on a
/// local path, where the native engine wrote the original's date to `mtime`; any other row's
/// `mtime` is the landed copy's, which the original needn't match, so it tells nothing. Nor does
/// the one of a copied link: a volume copy makes a new link, dated the moment it was made.
fn original_date(
    volumes: &dyn VolumeLookup,
    unit: &RollbackUnit,
    source: &dyn Volume,
    live: &FileEntry,
) -> Option<i64> {
    let is_copied_link = unit.size.is_none() && live.is_symlink;
    unit.source_mtime.or_else(|| {
        if is_copied_link {
            return None;
        }
        let dest = volumes.get(unit.dest_volume_id.as_ref()?)?;
        (source.local_path().is_some() && dest.local_path().is_some())
            .then_some(unit.mtime)
            .flatten()
    })
}

/// Whether the archive file that serves `volume` is no newer than the copy taken from it.
async fn archive_untouched_since(
    volumes: &dyn VolumeLookup,
    unit: &RollbackUnit,
    volume: &dyn Volume,
    copy_modified: Option<u64>,
) -> Result<(), SkipReason> {
    let Some(parent) = volumes.get(&unit.source_volume_id) else {
        return Err(SkipReason::UnverifiablePrecondition);
    };
    let archive_modified = match parent.get_metadata(volume.root()).await {
        Ok(entry) => entry.modified_at,
        Err(_) => None,
    };
    match (archive_modified, copy_modified) {
        (Some(archive), Some(copy)) if archive <= copy => Ok(()),
        _ => Err(SkipReason::UnverifiablePrecondition),
    }
}

/// What a run checks the originals by before a removal: a compress's record of what it packed,
/// and the links seen on the way to a copy's two ends.
pub(super) struct OriginalChecks<'a> {
    pub(super) packed: PackedOriginals<'a>,
    pub(super) links: LinksSinceCopy,
}

/// Where one operation's originals are recorded.
#[derive(Clone, Copy)]
pub(super) struct PackedOriginals<'a> {
    pub(super) writer: &'a OperationLogWriter,
    pub(super) op_id: &'a OperationId,
}

/// Why a pass refused: the reason, and the `seq` of the original it stopped at, when it was
/// one original rather than the record as a whole.
struct Refused {
    reason: SkipReason,
    held_by: Option<i64>,
}

impl From<SkipReason> for Refused {
    fn from(reason: SkipReason) -> Self {
        Refused { reason, held_by: None }
    }
}

/// How one pass over the originals ended, when it didn't refuse.
enum Pass {
    /// Every original is in place.
    AllThere,
    /// A pause was asked for part-way, so what the pass saw is about to go stale.
    Paused,
}

impl PackedOriginals<'_> {
    /// `Ok` when every original the operation packed is in place and unchanged; else why
    /// the archive stays: [`SkipReason::OriginalGone`] for one that's gone or changed,
    /// [`SkipReason::UnverifiablePrecondition`] when it can't be told, which includes a
    /// journal that never listed the originals or lost some of the rows. The original a
    /// refusal stopped at is journaled, so the history can name it.
    ///
    /// One stat per original, stopping at the first that fails. A pause parks between two
    /// of them and checks them all again on resume: what was seen before a long pause
    /// authorizes no delete. A stop answers a refusal at once: the caller reads the stop,
    /// not the reason.
    ///
    /// Reports each original as a step of its own, counted from zero again after a pause: on a
    /// slow server this is most of the undo, and the archive's one item says nothing of it.
    pub(super) async fn stay(&self, volumes: &dyn VolumeLookup, runner: &dyn RollbackRunner) -> Result<(), SkipReason> {
        loop {
            match self.check_each(volumes, runner).await {
                Ok(Pass::AllThere) => return Ok(()),
                Ok(Pass::Paused) => runner.wait_while_paused().await,
                Err(refused) => {
                    if !runner.should_stop()
                        && let Err(e) = self.writer.note_original_held_by(self.op_id, refused.held_by)
                    {
                        log::warn!(target: "operation_log", "rollback: which original held it back didn't record: {e}");
                    }
                    return Err(refused.reason);
                }
            }
        }
    }

    async fn check_each(&self, volumes: &dyn VolumeLookup, runner: &dyn RollbackRunner) -> Result<Pass, Refused> {
        let unread = |e: OperationLogStoreError| {
            log::warn!(target: "operation_log", "rollback: the packed originals didn't read: {e}");
            SkipReason::UnverifiablePrecondition
        };
        let conn = open_read_connection(self.writer.db_path()).map_err(unread)?;
        let Some(total) = read_originals_total(&conn, self.op_id).map_err(unread)? else {
            log::info!(
                target: "operation_log",
                "rollback: {} never recorded what it packed, so its archive stays", self.op_id
            );
            return Err(SkipReason::UnverifiablePrecondition.into());
        };
        let namer_of = |volume_id: &VolumeId| volumes.namer(volume_id);
        let reader = UnitReader::for_op(&conn, self.op_id, &namer_of).map_err(unread)?;
        let mut live_roots = LiveRoots::new(volumes);
        let mut listed = ListedFolder::default();
        let mut seen: u64 = 0;
        let mut after = -1;
        loop {
            let page = read_originals_page(&conn, self.op_id, after, ROLLBACK_PAGE).map_err(unread)?;
            let Some(last) = page.last() else { break };
            after = last.seq;
            for row in &page {
                report_checked(runner, seen, total, Some(&row.name));
                // A place the undo can't name says nothing about the archive's own path, which
                // is what `UnreadablePath` would claim.
                let unplaced = |_: SkipReason| SkipReason::UnverifiablePrecondition;
                let (volume_id, path) = reader
                    .place_of(&conn, row.dir_id, &row.name)
                    .map_err(unread)?
                    .map_err(unplaced)?;
                let path = live_roots.place(&volume_id, path).map_err(unplaced)?;
                original_unchanged(volumes, &mut listed, &volume_id, &path, row)
                    .await
                    .inspect_err(|reason| {
                        log::info!(
                            target: "operation_log",
                            "rollback: the archive stays, {reason:?} for {}",
                            LogPrivate::path(path.wire().as_ref())
                        );
                    })
                    .map_err(|reason| Refused {
                        reason,
                        held_by: Some(row.seq),
                    })?;
                seen += 1;
                // Asked after each stat, so the last one's answer still counts.
                if runner.should_stop() {
                    return Err(SkipReason::UnverifiablePrecondition.into());
                }
                if runner.is_paused() {
                    return Ok(Pass::Paused);
                }
            }
        }
        report_checked(runner, seen, total, None);
        if seen == total {
            Ok(Pass::AllThere)
        } else {
            log::warn!(
                target: "operation_log",
                "rollback: {} packed {total}, but its journal lists {seen}, so its archive stays", self.op_id
            );
            Err(SkipReason::UnverifiablePrecondition.into())
        }
    }
}

/// Tell the runner `checked` of the `total` originals are done, and that `next` is looked at
/// now.
fn report_checked(runner: &dyn RollbackRunner, checked: u64, total: u64, next: Option<&str>) {
    runner.report_progress(RollbackProgress {
        checking_originals: true,
        files_done: checked,
        files_total: total,
        bytes_done: 0,
        bytes_total: 0,
        current_name: next,
    });
}

/// Whether the original at `path` is still what was packed: a file at the recorded size
/// AND date, or a folder.
///
/// Stricter than a copy's check in one thing: an original that recorded no date can't be
/// proven, where a copy's older row still goes by when the copy ran.
async fn original_unchanged(
    volumes: &dyn VolumeLookup,
    listed: &mut ListedFolder,
    volume_id: &VolumeId,
    path: &AppPath,
    row: &OriginalRow,
) -> Result<(), SkipReason> {
    let Some(volume) = volumes.serving(volume_id, path).await else {
        return Err(SkipReason::UnverifiablePrecondition);
    };
    if answers_from_memory(&*volume) {
        return Err(SkipReason::UnverifiablePrecondition);
    }
    let live = match listed.stat(&*volume, path).await? {
        Some(seen) => seen,
        None => Seen::from(&stat_on(&*volume, path).await?),
    };
    // A link is never packed, so one here now took the original's name.
    if live.is_symlink || live.is_directory != (row.entry_type == EntryType::Dir) {
        return Err(SkipReason::OriginalGone);
    }
    if row.entry_type == EntryType::Dir {
        // Its contents are rows of their own; what else landed in it since isn't in the archive.
        return Ok(());
    }
    if row.size.is_none() || row.mtime.is_none() {
        return Err(SkipReason::UnverifiablePrecondition);
    }
    match verify_snapshot(row.size, row.mtime, live.size, live.modified_at) {
        SnapshotVerdict::Match => Ok(()),
        SnapshotVerdict::Drift if lists_upload_times(&*volume) => {
            let entry = listed.entry(&*volume, path).await?.ok_or(SkipReason::OriginalGone)?;
            match verify_snapshot(row.size, row.mtime, entry.size, entry.modified_at) {
                SnapshotVerdict::Match => Ok(()),
                SnapshotVerdict::Drift => Err(SkipReason::OriginalGone),
                SnapshotVerdict::Unverifiable => Err(SkipReason::UnverifiablePrecondition),
            }
        }
        SnapshotVerdict::Drift => Err(SkipReason::OriginalGone),
        SnapshotVerdict::Unverifiable => Err(SkipReason::UnverifiablePrecondition),
    }
}

/// Whether `volume`'s listings date a file by its upload while a stat answers the date
/// stored with it (`crates/cmdr-s3/DETAILS.md` § "Metadata"). A compress records a file
/// inside a selected folder off its folder's listing, so there a stat alone would read
/// every unchanged one as changed.
///
/// ❗ Only where a listing is as true as a stat, as S3's is. An SMB server or an NTFS folder
/// can list a changed file at its old date, and trusting that would delete the only copy.
fn lists_upload_times(volume: &dyn Volume) -> bool {
    volume.backend_kind() == BackendKind::S3
}

/// Whether `volume` is a view over a repo it holds open, whose stat can still answer for a
/// file after the repo is gone from the disk: git's object store and restic's loaded index.
/// So nothing it says proves an original is there. An archive's volume isn't one of them: it
/// asks for the archive file's own size and date each time.
fn answers_from_memory(volume: &dyn Volume) -> bool {
    matches!(volume.backend_kind(), BackendKind::GitPortal | BackendKind::Restic)
}

/// What the check reads of one live entry.
#[derive(Clone, Copy)]
struct Seen {
    is_symlink: bool,
    is_directory: bool,
    size: Option<u64>,
    modified_at: Option<u64>,
}

impl From<&FileEntry> for Seen {
    fn from(entry: &FileEntry) -> Self {
        Seen {
            is_symlink: entry.is_symlink,
            is_directory: entry.is_directory,
            size: entry.size,
            modified_at: entry.modified_at,
        }
    }
}

/// The last folder listed for [`original_unchanged`]: a compress lists a folder's files
/// together, so one folder at a time answers for all of them.
#[derive(Default)]
struct ListedFolder {
    folder: Option<AppPathBuf>,
    entries: HashMap<AppPathBuf, Seen>,
}

impl ListedFolder {
    /// `path`'s entry off its folder's listing, where a stat would list that folder anyway (a
    /// phone, `Volume::stat_lists_the_parent`): a stat per file would list a folder of 10,000
    /// photos 10,000 times. `None` asks for a stat: everywhere else, and for a miss, so the
    /// volume itself says what a missing name means.
    async fn stat(&mut self, volume: &dyn Volume, path: &AppPath) -> Result<Option<Seen>, SkipReason> {
        if !volume.stat_lists_the_parent() || path.parent().is_none() {
            return Ok(None);
        }
        self.entry(volume, path).await
    }

    /// What `path`'s folder lists it as, `None` when it doesn't list it.
    async fn entry(&mut self, volume: &dyn Volume, path: &AppPath) -> Result<Option<Seen>, SkipReason> {
        let folder = path.parent().ok_or(SkipReason::UnverifiablePrecondition)?;
        if self.folder.as_deref() != Some(folder) {
            let entries = volume
                .list_directory(folder, None)
                .await
                .map_err(|e| missing_original(volume, path, &e))?;
            self.entries = entries
                .into_iter()
                .map(|entry| {
                    let seen = Seen::from(&entry);
                    (entry.path, seen)
                })
                .collect();
            self.folder = Some(folder.to_owned());
        }
        Ok(self.entries.get(path).copied())
    }
}

/// The live entry at an original's place, and the volume that serves it, or why it can't be
/// told ([`missing_original`]); a volume that isn't connected proves nothing.
async fn stat_original(
    volumes: &dyn VolumeLookup,
    volume_id: &VolumeId,
    path: &AppPath,
) -> Result<(Arc<dyn Volume>, FileEntry), SkipReason> {
    // Through the route that serves the path: an extract's original sits inside an archive.
    let Some(volume) = volumes.serving(volume_id, path).await else {
        return Err(SkipReason::UnverifiablePrecondition);
    };
    let entry = stat_on(&*volume, path).await?;
    Ok((volume, entry))
}

async fn stat_on(volume: &dyn Volume, path: &AppPath) -> Result<FileEntry, SkipReason> {
    volume
        .get_metadata(path)
        .await
        .map_err(|e| missing_original(volume, path, &e))
}

/// What a read of an original that answered `error` says: a `NotFound` the volume still
/// reaches is [`SkipReason::OriginalGone`]; any other error, or a path outside the volume's
/// root, proves nothing, so it's [`SkipReason::UnverifiablePrecondition`].
fn missing_original(volume: &dyn Volume, path: &AppPath, error: &VolumeError) -> SkipReason {
    match error {
        VolumeError::NotFound(_) if path.starts_with(volume.root()) => SkipReason::OriginalGone,
        _ => SkipReason::UnverifiablePrecondition,
    }
}
