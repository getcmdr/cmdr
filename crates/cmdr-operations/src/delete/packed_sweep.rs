//! The permanent delete of a compress's originals ("Move into the archive"): it
//! takes only what that compress packed (`../packed_originals.rs`), and only
//! while each file is still what went into the archive.
//!
//! The same rule a move's source sweep follows
//! (`../transfer/volume/source_sweep.rs`), with three differences a permanent
//! delete that may run hours later needs: a file nothing can vouch for stays, a
//! file is judged right before its own delete (a local one by its own `lstat`, a
//! remote one by a listing at most [`LISTING_STAYS_FRESH`] old), and it reports
//! progress, pauses, and cancels between files as any delete does.
//!
//! ❗ Nothing goes unless the archive is still where that compress put it, asked once
//! this delete has its lanes: undoing the compress from the history removes the
//! archive, and it finds every original in place while this delete still waits for
//! a person's yes.
//!
//! ❌ Never hand these sources to the ordinary walkers: those delete what their
//! own fresh scan finds. `DETAILS.md` § "Originals a compress packed".

mod attributes;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::metadata::UserFlags;
use cmdr_fs::volume::{EntryKind, Volume, VolumeError};

use super::super::event_sinks::OperationEventSink;
use super::super::journal::OriginalsGone;
use super::super::packed_attributes::Answers;
use super::super::packed_originals::{PackedOriginals, Verdict, judge_file, local_file, missed_listed_flags};
use super::super::sidecar_pairs::{Rows, items_first};
use super::super::state::WriteOperationState;
use super::super::transfer::left_in_source::LeftInSource;
use super::super::transfer::volume::{
    PathRole, failed_path_text, label_of, leftover_folder_name, listed_path, map_failure_after_wait,
};
use super::super::transfer::volume_outage::{LostConnection, OutageFailure, cancelled, through_outages};
use super::super::types::{
    CancelRollback, SourceItemOutcome, WriteCancelledEvent, WriteCompleteEvent, WriteOperationError,
    WriteOperationPhase, WriteOperationType, WriteProgressEvent, WriteSourceItemDoneEvent,
};

/// How old a remote folder's listing may be when a file is deleted on its word.
/// A folder whose listing takes long to read is read again less often
/// ([`Level::is_stale`]), so re-reading never dominates the delete.
const LISTING_STAYS_FRESH: Duration = Duration::from_secs(5);

/// What stayed under one top-level source.
// DEFAULT-OK: zero is "nothing has stayed yet", true of a sweep that hasn't looked
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Stayed {
    appeared: u32,
    changed: u32,
    unproven: u32,
    not_held: u32,
    /// A folder or a junk file the volume wouldn't let go of, or the tags of an item that stays.
    refused: bool,
}

impl Stayed {
    /// Counts one item that stays for `verdict`; the two that don't keep one add nothing.
    fn count(&mut self, verdict: Verdict) {
        match verdict {
            Verdict::Changed => self.changed += 1,
            Verdict::Unproven => self.unproven += 1,
            Verdict::NotHeld => self.not_held += 1,
            Verdict::Unchanged | Verdict::Gone => {}
        }
    }

    fn anything(&self) -> bool {
        self.refused || self.appeared + self.changed + self.unproven + self.not_held > 0
    }
}

/// Why a sweep of one source stopped.
pub(super) struct SweepStop {
    path: AppPathBuf,
    error: VolumeError,
    /// Boxed: it's rare, and every sweep `Result` carries this type by value.
    lost: Option<Box<LostConnection>>,
    /// Refused before any volume call: a file wearing a lock.
    locked: bool,
}

impl SweepStop {
    fn at(path: &AppPath, error: VolumeError) -> Self {
        Self {
            path: path.to_owned(),
            error,
            lost: None,
            locked: false,
        }
    }

    fn cancelled(path: &AppPath) -> Self {
        Self::at(path, cancelled())
    }

    fn into_error(self) -> WriteOperationError {
        if self.locked {
            return WriteOperationError::FileLocked {
                path: failed_path_text(&self.path),
            };
        }
        map_failure_after_wait(&self.path, PathRole::Source, self.error, self.lost.map(|lost| *lost))
    }
}

impl OutageFailure for SweepStop {
    fn volume_error(&self) -> &VolumeError {
        &self.error
    }

    fn into_cancelled(self) -> Self {
        Self::cancelled(&self.path)
    }

    fn with_lost_connection(mut self, lost: Option<LostConnection>) -> Self {
        self.lost = lost.map(Box::new);
        self
    }
}

/// How far the delete has got, across every run of the sweep.
struct Tally {
    files_done: usize,
    bytes_done: u64,
    last_emit: crate::rt::Instant,
}

struct Sweep<'s> {
    volume: &'s Arc<dyn Volume>,
    volume_id: &'s str,
    events: &'s dyn OperationEventSink,
    operation_id: &'s str,
    state: &'s Arc<WriteOperationState>,
    packed: &'s PackedOriginals,
    files_total: usize,
    bytes_total: u64,
    tally: Mutex<Tally>,
    /// What a volume that isn't a local disk said its files wear.
    attributes: Mutex<Answers>,
    /// The sources in the order they go, so one ask covers many.
    sources: Vec<AppPathBuf>,
}

/// Deletes `sources` as far as compress `packed_by` vouches for them, and
/// reports what stayed on the completion event. Answers what went. With no record of that compress
/// (the app restarted since), everything stays.
#[allow(
    clippy::too_many_arguments,
    reason = "the volume delete's own inputs plus the compress it follows"
)]
pub(super) async fn delete_packed_originals(
    volume: &Arc<dyn Volume>,
    volume_id: &str,
    events: &dyn OperationEventSink,
    operation_id: &str,
    state: &Arc<WriteOperationState>,
    sources: &[AppPathBuf],
    packed_by: &str,
) -> Result<OriginalsGone, WriteOperationError> {
    super::super::mount_boundary::refuse_deleting_a_volume_mount(&**volume, sources, state).await?;
    let packed = state
        .scope()
        .stores()
        .packed_originals()
        .of(packed_by)
        .filter(|packed| packed.was_read_from(&**volume));
    let mut left = LeftInSource::default();
    let mut tally = (0, 0);
    let archive_in_place = match &packed {
        Some(packed) => archive_in_place(state, packed)
            .await
            .map_err(|stop| ended_early(events, operation_id, 0, stop))?,
        None => false,
    };
    if let Some(packed) = packed.as_ref().filter(|_| archive_in_place) {
        let (files_total, bytes_total) = packed.totals();
        let in_order = items_first(sources);
        let sweep = Sweep {
            volume,
            volume_id,
            events,
            operation_id,
            state,
            packed,
            files_total,
            bytes_total,
            tally: Mutex::new(Tally {
                files_done: 0,
                bytes_done: 0,
                last_emit: crate::rt::now(),
            }),
            attributes: Mutex::default(),
            sources: in_order.iter().map(|(source, _)| (*source).clone()).collect(),
        };
        sweep.report(None);
        for (index, (source, item)) in in_order.into_iter().enumerate() {
            let stayed = match sweep.sweep_source(index, item.map(|item| &**item)).await {
                Ok(stayed) => stayed,
                Err(stop) => return Err(sweep.end_on(stop)),
            };
            sweep.source_done(source, &stayed);
            left.note_packed(
                leftover_folder_name(source, packed.walked(source)),
                stayed.appeared,
                stayed.changed,
                stayed.unproven,
                stayed.not_held,
            );
        }
        tally = sweep.done_so_far();
    } else {
        log::warn!(
            target: "delete",
            "op={operation_id}: all {} originals of compress {packed_by} stay: {}",
            sources.len(),
            if packed.is_some() { "its archive isn't there as it was made" } else { "no record of what it packed" }
        );
        for source in sources {
            let was_folder = packed.as_ref().is_some_and(|packed| packed.walked(source));
            left.note_packed(leftover_folder_name(source, was_folder), 0, 0, 1, 0);
        }
        if packed.is_some() {
            left.note_archive_unconfirmed();
        }
    }
    state.scope().stores().packed_originals().release(packed_by);
    events.emit_complete(WriteCompleteEvent {
        operation_id: operation_id.to_string(),
        operation_type: WriteOperationType::Delete,
        files_processed: tally.0,
        files_skipped: 0,
        bytes_processed: tally.1,
        appeared_during_move: left.appeared_during_move(),
        top_level_skipped: None,
        refused: None,
        may_be_deleted: None,
        metadata_left_behind: None,
        durability_unconfirmed: None,
        locked_kept: None,
        already_gone: None,
        attribute_skips: None,
        left_out: None,
        skip_reasons: Vec::new(),
        out_of_reach: None,
        asked_about_archive: None,
        kept_aside: Vec::new(),
        unlisted_in_archive: 0,
    });
    Ok(OriginalsGone {
        files: tally.0,
        bytes: tally.1,
    })
}

/// Whether the archive `packed` went into is still there as it was made. A share that
/// dropped is waited for, like the originals' own; anything else that leaves doubt is a no.
pub(super) async fn archive_in_place(
    state: &Arc<WriteOperationState>,
    packed: &PackedOriginals,
) -> Result<bool, SweepStop> {
    let Some((made, volume)) = packed.made_on(state) else {
        return Ok(false);
    };
    through_outages(state, &[&volume], || async {
        match made.is_in_place_on(&*volume).await {
            Ok(in_place) => Ok(in_place),
            Err(error) if error.transport_fault().is_some() || matches!(error, VolumeError::Cancelled(_)) => {
                Err(SweepStop::at(&made.path, error))
            }
            Err(error) => {
                log::warn!(target: "delete", "the archive didn't answer: {}", LogError(&error));
                Ok(false)
            }
        }
    })
    .await
}

/// The typed error a stopped delete ends with, a cancel announced.
fn ended_early(
    events: &dyn OperationEventSink,
    operation_id: &str,
    files_processed: usize,
    stop: SweepStop,
) -> WriteOperationError {
    if !stop.locked && matches!(stop.error, VolumeError::Cancelled(_)) {
        events.emit_cancelled(WriteCancelledEvent {
            operation_id: operation_id.to_string(),
            operation_type: WriteOperationType::Delete,
            files_processed,
            rollback: CancelRollback::none(),
        });
        return WriteOperationError::Cancelled {
            message: "Operation cancelled by user".into(),
        };
    }
    stop.into_error()
}

/// One folder the sweep is inside.
struct Level {
    dir: AppPathBuf,
    /// The packed files the first listing named, still to judge.
    files: Vec<AppPathBuf>,
    /// The packed folders it named, still to open.
    folders: Vec<AppPathBuf>,
    /// The packed `._name` files beside an item it also named. They hold that item's
    /// tags, so each waits until the item has gone, and stays with one that stays.
    sidecars: Vec<AppPathBuf>,
    /// The rows the files are judged by, re-read when they get old.
    rows: Rows,
    listed_at: crate::rt::Instant,
    listing_took: Duration,
    stays: bool,
}

impl Level {
    fn is_stale(&self) -> bool {
        crate::rt::since(self.listed_at) > LISTING_STAYS_FRESH.max(self.listing_took * 10)
    }
}

impl Sweep<'_> {
    /// Sweeps one top-level source. A share that drops is waited for and the
    /// sweep runs again from the top, listing and judging everything anew: a
    /// file saved over during the outage stays, and one already deleted isn't
    /// listed. ❌ Never one delete tried again blind.
    ///
    /// `tags_of`: the item whose tags `source` holds, when that's a source too and so
    /// was swept before it.
    async fn sweep_source(&self, index: usize, tags_of: Option<&AppPath>) -> Result<Stayed, SweepStop> {
        let again = AtomicBool::new(false);
        through_outages(self.state, &[self.volume], || async {
            if again.swap(true, Ordering::Relaxed) {
                self.attributes.lock_ignore_poison().forget();
            }
            if let Some(item) = tags_of {
                match self.volume.entry_kind(item).await {
                    // Uncounted: the item is what the person hears about.
                    Ok(_) => {
                        return Ok(Stayed {
                            refused: true,
                            ..Stayed::default()
                        });
                    }
                    Err(VolumeError::NotFound(_)) => {}
                    Err(error) => return Err(SweepStop::at(item, error)),
                }
            }
            self.sweep_once(index).await
        })
        .await
    }

    async fn sweep_once(&self, index: usize) -> Result<Stayed, SweepStop> {
        let source = &self.sources[index];
        let mut stayed = Stayed::default();
        if self.state.stop_or_park_async().await {
            return Err(SweepStop::cancelled(source));
        }
        match self.volume.entry_kind(source).await {
            Ok(EntryKind::Directory) if self.packed.walked(source) => {
                self.sweep_folder(source, &mut stayed).await?;
            }
            Ok(EntryKind::File) if self.packed.packed(source) => match self.volume.get_metadata(source).await {
                Ok(entry) => {
                    let mut rows = HashMap::from([(source.to_owned(), entry)]);
                    // A local file's own look has it
                    if local_file(&**self.volume, source).is_none() {
                        rows.extend(self.sidecar_beside(source).await?);
                    }
                    let rows = Rows::new(rows);
                    let later = &self.sources[index + 1..];
                    self.delete_files(std::slice::from_ref(source), later, &rows, &mut stayed)
                        .await?;
                }
                Err(VolumeError::NotFound(_)) => {}
                Err(error) => return Err(SweepStop::at(source, error)),
            },
            // Something else took the name since: a link, or a folder for a file.
            Ok(_) if self.packed.packed(source) || self.packed.walked(source) => stayed.changed += 1,
            Ok(_) => stayed.unproven += 1,
            Err(VolumeError::NotFound(_)) => {}
            Err(error) => return Err(SweepStop::at(source, error)),
        }
        Ok(stayed)
    }

    /// Sweeps a folder the compress walked, deepest folders first. The folders
    /// it's inside live on the heap, ❌ never in nested futures (#1541).
    async fn sweep_folder(&self, folder: &AppPath, stayed: &mut Stayed) -> Result<(), SweepStop> {
        // Its flags, which a nested folder's row in its parent's listing says. A local one's are
        // read right before it goes.
        let top_row = match local_file(&**self.volume, folder) {
            Some(_) => None,
            None => match self.volume.get_metadata(folder).await {
                Ok(row) => Some(row),
                Err(VolumeError::NotFound(_)) => return Ok(()),
                Err(error) => return Err(SweepStop::at(folder, error)),
            },
        };
        let mut inside: Vec<Level> = Vec::new();
        inside.extend(self.open(folder.to_owned(), stayed).await?);
        while let Some(level) = inside.last_mut() {
            if self.state.stop_or_park_async().await {
                return Err(SweepStop::cancelled(&level.dir));
            }
            if !level.files.is_empty() {
                // `None`: this backend deletes one file per call.
                let batch = self.volume.delete_batch_size().map_or(1, std::num::NonZeroUsize::get);
                let files: Vec<AppPathBuf> = level.files.drain(..batch.min(level.files.len())).collect();
                if local_file(&**self.volume, &level.dir).is_none() && level.is_stale() {
                    self.read_rows(level).await?;
                }
                let before = *stayed;
                self.delete_files(&files, &level.files, &level.rows, stayed).await?;
                level.stays |= *stayed != before;
                continue;
            }
            if let Some(child) = level.folders.pop() {
                inside.extend(self.open(child, stayed).await?);
                continue;
            }
            if !level.sidecars.is_empty() {
                self.read_rows(level).await?;
                for sidecar in std::mem::take(&mut level.sidecars) {
                    if level.rows.hold_item_of(&sidecar) {
                        level.stays = true;
                        // Its item was counted, unless it went and came back.
                        stayed.refused = true;
                    } else {
                        level.files.push(sidecar);
                    }
                }
                continue;
            }
            let Some(level) = inside.pop() else { break };
            let row = match inside.last() {
                Some(parent) => parent.rows.by_path.get(&level.dir),
                None => top_row.as_ref(),
            };
            let flags = row.map_or(UserFlags::NONE, missed_listed_flags);
            let stays = level.stays || !self.remove_folder(&level.dir, flags, stayed).await?;
            if let Some(parent) = inside.last_mut() {
                parent.stays |= stays;
            }
        }
        Ok(())
    }

    /// Lists `dir` and sorts its entries into what the compress packed and what
    /// it didn't. `None` for a folder that's gone.
    ///
    /// ❗ The compress's own listing call (`list_directory`), ❌ never
    /// `list_directory_as_source`: the two hide different sidecars.
    async fn open(&self, dir: AppPathBuf, stayed: &mut Stayed) -> Result<Option<Level>, SweepStop> {
        let mut level = Level {
            dir,
            files: Vec::new(),
            folders: Vec::new(),
            sidecars: Vec::new(),
            rows: Rows::default(),
            listed_at: crate::rt::now(),
            listing_took: Duration::ZERO,
            stays: false,
        };
        if !self.read_rows(&mut level).await? {
            return Ok(None);
        }
        for (path, entry) in &level.rows.by_path {
            let holds_tags = level.rows.hold_item_of(path);
            match self.kind_of(path, entry).await? {
                Some(EntryKind::Directory) if self.packed.walked(path) => level.folders.push(path.clone()),
                Some(EntryKind::File) if holds_tags && self.packed.packed(path) => level.sidecars.push(path.clone()),
                Some(EntryKind::File) if self.packed.packed(path) => level.files.push(path.clone()),
                // Judged once nothing else is left, by `remove_folder`.
                Some(EntryKind::File) if self.packed.left_out_as_junk(entry) => {}
                // Tags added since: their item stays for them, or is new and counted itself.
                // If it goes after all, `remove_folder` finds them.
                Some(EntryKind::File) if holds_tags => {}
                Some(_) => {
                    stayed.appeared += 1;
                    level.stays = true;
                }
                None => {}
            }
        }
        Ok(Some(level))
    }

    /// What a listed entry is; `None` for one that has gone since. A listing's
    /// `is_directory` can be a link's target, so those ask the volume.
    async fn kind_of(&self, path: &AppPath, entry: &FileEntry) -> Result<Option<EntryKind>, SweepStop> {
        if !entry.is_directory && !entry.is_symlink {
            return Ok(Some(EntryKind::File));
        }
        match self.volume.entry_kind(path).await {
            Ok(kind) => Ok(Some(kind)),
            Err(VolumeError::NotFound(_)) => Ok(None),
            Err(error) => Err(SweepStop::at(path, error)),
        }
    }

    /// Reads `level`'s rows (again). `false` when the folder is gone.
    async fn read_rows(&self, level: &mut Level) -> Result<bool, SweepStop> {
        // Dated from before the read: that's how old its rows can be.
        let asked_at = crate::rt::now();
        let Some(entries) = self.list(&level.dir).await? else {
            level.rows = Rows::default();
            return Ok(false);
        };
        level.listed_at = asked_at;
        level.listing_took = crate::rt::since(asked_at);
        level.rows = Rows::new(entries);
        Ok(true)
    }

    async fn list(&self, dir: &AppPath) -> Result<Option<HashMap<AppPathBuf, FileEntry>>, SweepStop> {
        let entries = match self.volume.list_directory(dir, None).await {
            Ok(entries) => entries,
            Err(VolumeError::NotFound(_)) => return Ok(None),
            Err(error) => return Err(SweepStop::at(dir, error)),
        };
        let mut rows = HashMap::with_capacity(entries.len());
        for entry in entries {
            // A row whose name climbs (`../x`) stops the delete: nothing under it is ours.
            let path = listed_path(&entry)
                .map_err(|error| SweepStop::at(dir, error))?
                .into_owned();
            rows.insert(path, entry);
        }
        Ok(Some(rows))
    }

    /// Judges each of `files` right now and deletes the ones that are still what
    /// went into the archive. One missing from `rows` has gone already. `later`: the files whose
    /// turn comes next, so a server is asked about them in the same go.
    async fn delete_files(
        &self,
        files: &[AppPathBuf],
        later: &[AppPathBuf],
        rows: &Rows,
        stayed: &mut Stayed,
    ) -> Result<(), SweepStop> {
        let mut doomed = Vec::with_capacity(files.len());
        for (index, file) in files.iter().enumerate() {
            let Some(row) = rows.by_path.get(file) else { continue };
            let mut verdict = judge_file(self.state, &**self.volume, self.packed, file, row).await;
            // Deleting it may take its `._name` along. A local file's own look has that one.
            if verdict == Verdict::Unchanged && local_file(&**self.volume, file).is_some() {
                verdict = self.judge_skipped_sidecars(rows.sidecars_of(file)).await?;
            } else if verdict == Verdict::Unchanged {
                verdict = self.judge_sidecars(rows.sidecars_of(file)).await?;
                if verdict == Verdict::Unchanged && !self.is_plain(file, files[index..].iter().chain(later)).await? {
                    verdict = Verdict::NotHeld;
                }
            }
            match verdict {
                Verdict::Unchanged => doomed.push(file.clone()),
                kept => stayed.count(kept),
            }
        }
        for file in &doomed {
            if self.wears_a_lock(file).await {
                return Err(SweepStop {
                    locked: true,
                    ..SweepStop::cancelled(file)
                });
            }
        }
        // One file at a time unless the backend batches, so nothing sits between a
        // judgment and its delete. Every file that went is counted before the first
        // failure ends the delete.
        let results = match doomed.as_slice() {
            [] => return Ok(()),
            [file] => vec![
                self.volume
                    .delete_with_cancel(file, Some(&self.state.backend_cancel))
                    .await,
            ],
            files => self.volume.delete_files(files).await,
        };
        let mut failure = None;
        for (file, result) in doomed.iter().zip(results) {
            match result {
                Ok(()) => self.file_done(file),
                Err(VolumeError::NotFound(_)) => {}
                Err(error) => {
                    failure.get_or_insert_with(|| SweepStop::at(file, error));
                }
            }
        }
        failure.map_or(Ok(()), Err)
    }

    /// Whether `file` wears a lock the OS would delete through (Windows' read-only file).
    async fn wears_a_lock(&self, file: &AppPath) -> bool {
        if !crate::local_disk::ASKS_ABOUT_LOCKS {
            return false;
        }
        let Some(native) = local_file(&**self.volume, file) else {
            return false;
        };
        let runtime = self.state.scope().host().runtime();
        // An unanswered question leaves the refusal to the delete itself.
        runtime
            .spawn_blocking(move || crate::local_disk::locked_against_removal(&native))
            .await
            .unwrap_or(false)
    }

    /// Removes a folder everything packed has left, or says it stays (`false`).
    ///
    /// ❗ Lists it once more first: a file that landed since the sweep opened it
    /// is seen here, and a WebDAV server deletes a folder with whatever it holds.
    /// ❗ Its `._name` goes along with it, so that one is judged too, and so are the tags and
    /// flags it wears itself: nothing about a folder's dates shows a change of those.
    /// `listed_flags`: the ones its row said a person would miss, for one that isn't on a local disk.
    async fn remove_folder(
        &self,
        dir: &AppPath,
        listed_flags: UserFlags,
        stayed: &mut Stayed,
    ) -> Result<bool, SweepStop> {
        let sidecar = self.sidecar_beside(dir).await?;
        let verdict = self
            .judge_sidecars(sidecar.iter().map(|(path, row)| (path, row)))
            .await?;
        if !matches!(verdict, Verdict::Unchanged | Verdict::Gone) {
            stayed.count(verdict);
            return Ok(false);
        }
        // Together, so a slow server answers both in one round trip's time.
        let (rows, held) = futures_util::join!(self.list(dir), self.holds_folder(dir));
        let Some(rows) = rows? else {
            return Ok(true);
        };
        let held = held? && listed_flags.is_empty();
        let mut junk = Vec::new();
        let mut newcomers = 0;
        for (path, entry) in &rows {
            match self.kind_of(path, entry).await? {
                Some(EntryKind::File) if !self.packed.packed(path) && self.packed.left_out_as_junk(entry) => {
                    junk.push(path.clone());
                }
                Some(_) => newcomers += 1,
                None => {}
            }
        }
        if newcomers > 0 {
            stayed.appeared += newcomers;
            return Ok(false);
        }
        if !held {
            stayed.count(Verdict::NotHeld);
            return Ok(false);
        }
        if !junk.is_empty() {
            for (path, result) in junk.iter().zip(self.volume.delete_files(&junk).await) {
                match result {
                    Ok(()) | Err(VolumeError::NotFound(_)) => {}
                    Err(error) => return self.kept_by_the_volume(path, error, stayed),
                }
            }
        }
        match self
            .volume
            .delete_directory(dir, Some(&self.state.backend_cancel))
            .await
        {
            Ok(()) | Err(VolumeError::NotFound(_)) => Ok(true),
            Err(error) => self.kept_by_the_volume(dir, error, stayed),
        }
    }

    /// A folder (or the junk in it) the volume wouldn't remove stays, as in any
    /// delete; only a dropped share or a cancel stops the sweep there.
    fn kept_by_the_volume(&self, path: &AppPath, error: VolumeError, stayed: &mut Stayed) -> Result<bool, SweepStop> {
        if error.transport_fault().is_some() || matches!(error, VolumeError::Cancelled(_)) {
            return Err(SweepStop::at(path, error));
        }
        log::warn!(
            target: "delete",
            "op={}: {} stays: {}",
            self.operation_id,
            LogPrivate::path(path),
            LogError(&error)
        );
        stayed.refused = true;
        Ok(false)
    }

    /// One file is deleted: journals and counts it.
    fn file_done(&self, file: &AppPath) {
        let bytes = self.packed.size_of(file);
        super::super::journal::record_volume_leaf(
            self.state.scope(),
            cmdr_operation_log::types::EntryType::File,
            self.volume_id,
            file,
            None,
            i64::try_from(bytes).ok(),
            None,
            false,
            cmdr_operation_log::types::ItemOutcome::Done,
        );
        let due = {
            let mut tally = self.tally.lock_ignore_poison();
            tally.files_done += 1;
            tally.bytes_done += bytes;
            crate::rt::since(tally.last_emit) >= self.state.progress_interval
        };
        if due {
            self.report(label_of(file));
        }
    }

    fn done_so_far(&self) -> (usize, u64) {
        let tally = self.tally.lock_ignore_poison();
        (tally.files_done, tally.bytes_done)
    }

    /// Reports the progress so far, to the dialog and the status cache alike.
    fn report(&self, current_file: Option<String>) {
        let (files_done, bytes_done) = {
            let mut tally = self.tally.lock_ignore_poison();
            tally.last_emit = crate::rt::now();
            (tally.files_done, tally.bytes_done)
        };
        self.state.emit_progress_via_sink(
            self.events,
            WriteProgressEvent::new(
                self.operation_id.to_string(),
                WriteOperationType::Delete,
                WriteOperationPhase::Deleting,
                current_file.clone(),
                files_done,
                self.files_total,
                bytes_done,
                self.bytes_total,
            ),
        );
        self.state.scope().status().update(
            self.operation_id,
            WriteOperationPhase::Deleting,
            current_file,
            files_done,
            self.files_total,
            bytes_done,
            self.bytes_total,
        );
    }

    fn source_done(&self, source: &AppPath, stayed: &Stayed) {
        // A kept FILE was left alone whole; a folder that stays may have lost files.
        let left_alone = stayed.anything() && !self.packed.walked(source);
        self.events.emit_source_item_done(WriteSourceItemDoneEvent {
            operation_id: self.operation_id.to_string(),
            source_path: failed_path_text(source),
            source_removed: !stayed.anything(),
            outcome: if left_alone {
                SourceItemOutcome::Skipped
            } else {
                SourceItemOutcome::Done
            },
            skip_reason: left_alone.then_some(if stayed.unproven + stayed.not_held > 0 {
                cmdr_operation_log::types::SkipReason::UnverifiablePrecondition
            } else {
                cmdr_operation_log::types::SkipReason::Drift
            }),
        });
    }

    /// The typed error a stopped sweep ends the delete with, its progress on the
    /// record first (the `write-error` reads it) and a cancel announced.
    fn end_on(&self, stop: SweepStop) -> WriteOperationError {
        self.report(None);
        ended_early(self.events, self.operation_id, self.done_so_far().0, stop)
    }
}
