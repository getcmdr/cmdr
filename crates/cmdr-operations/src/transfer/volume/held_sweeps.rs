//! A cross-volume move's held source sweeps: the top-level sources whose copies
//! landed and whose originals wait for the destination's device barrier before
//! they go, so a move of N loose files pays about one barrier per interval
//! instead of N (#1148).
//!
//! The must-holds, in short: a source goes only after a barrier that STARTED
//! after its copy landed confirmed; a refused barrier keeps its whole batch; a
//! cancel sweeps nothing more, while a failed loop still sweeps the tail best
//! effort, its own error the one reported. The rule, its why, and its tests:
//! `../DETAILS.md` § Durability,
//! "Cross-volume move".

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_operation_log::types::OperationId;
use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::super::super::both_places::{Finished, InBoth};
use super::super::super::comparing_progress::ComparingProgress;
use super::super::super::event_sinks::OperationEventSink;
use super::super::super::journal::{self, TransferRoots};
use super::super::super::ledger::WrittenFile;
use super::super::super::locked_sources::LockedPlan;
use super::super::super::state::WriteOperationState;
use super::super::super::types::{TransferRole, WriteOperationError, WriteOperationType};
use super::super::super::volume_streams::leaves_streams_behind;
use super::super::left_in_source::LeftInSource;
use super::super::originals_progress::OriginalsProgress;
use super::super::transfer_driver::{SourceVerdict, emit_source_outcome};
use super::both_places::{Compared, compare};
use super::displaced_destination::DisplacedLedger;
use super::held_source::HeldSource;
use super::listed_name::label_of;
use super::local_mounts::LocalMounts;
use super::removals::Removals;
use super::source_ledger::CarriedSource;
use super::source_sweep::{Sparing, Swept, leftover_folder_name, sweep_carried_source};
use super::transfer_error::{PathRole, failed_path_text, map_volume_error, source_not_removed};
use super::undated_originals::{UndatedNotes, UndatedOriginals};
use crate::rt::Instant;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{Volume, VolumeError, VolumeId};

/// The move's held sweeps, and the context every sweep runs in.
pub(super) struct HeldSweeps {
    pub(super) state: Arc<WriteOperationState>,
    pub(super) events: Arc<dyn OperationEventSink>,
    pub(super) operation_id: OperationId,
    pub(super) source_volume: Arc<dyn Volume>,
    pub(super) dest_volume: Arc<dyn Volume>,
    pub(super) locked: Arc<LockedPlan>,
    pub(super) left_in_source: Arc<Mutex<LeftInSource>>,
    pub(super) displaced: Arc<DisplacedLedger>,
    pub(super) journal_volumes: Option<(VolumeId, VolumeId)>,
    /// The originals that stay for want of a date alone, `None` where nobody is asked about them.
    undated: Option<UndatedNotes>,
    /// Nobody was warned about the streams this move leaves behind, so an original that holds some
    /// stays (`stream_losses.rs`).
    keeps_streams: bool,
    /// Asked between a barrier and its first delete, and after a sweep that
    /// read something as already gone (`local_mounts.rs`).
    mounts: LocalMounts,
    /// In copy order. A source leaves only once it's swept, so whatever is here
    /// when the move stops is still in both places.
    held: Mutex<Vec<HeldSource>>,
    /// The sources that are gone whole: something under the others had to stay.
    gone: AtomicUsize,
    /// The files the swept sources carried, and how many of those are gone.
    swept_files: AtomicUsize,
    gone_files: AtomicUsize,
    last_barrier: Mutex<Instant>,
    interval: Duration,
}

impl HeldSweeps {
    #[allow(
        clippy::too_many_arguments,
        reason = "the context a source sweep and the steps after it run in"
    )]
    pub(super) fn new(
        state: Arc<WriteOperationState>,
        events: Arc<dyn OperationEventSink>,
        operation_id: OperationId,
        source_volume: Arc<dyn Volume>,
        dest_volume: Arc<dyn Volume>,
        locked: Arc<LockedPlan>,
        left_in_source: Arc<Mutex<LeftInSource>>,
        displaced: Arc<DisplacedLedger>,
        journal_volumes: Option<(VolumeId, VolumeId)>,
        warned_of_lost_streams: bool,
    ) -> Self {
        let interval = state.barriers.interval();
        let mounts = LocalMounts::capture(&*source_volume, &*dest_volume, journal_volumes.as_ref());
        let undated = UndatedNotes::of(&state, journal_volumes.as_ref(), &source_volume, &dest_volume);
        let keeps_streams = !warned_of_lost_streams && leaves_streams_behind(&*source_volume, &*dest_volume);
        Self {
            undated,
            keeps_streams,
            mounts,
            state,
            events,
            operation_id,
            source_volume,
            dest_volume,
            locked,
            left_in_source,
            displaced,
            journal_volumes,
            held: Mutex::new(Vec::new()),
            gone: AtomicUsize::new(0),
            swept_files: AtomicUsize::new(0),
            gone_files: AtomicUsize::new(0),
            last_barrier: Mutex::new(crate::rt::now()),
            interval,
        }
    }

    /// Holds one landed source until a barrier covers it.
    pub(super) fn hold(&self, source: HeldSource) {
        self.held.lock_ignore_poison().push(source);
    }

    /// How many landed sources are still unswept, so in both places. One a stop
    /// caught halfway counts: part of it still stands.
    pub(super) fn unswept(&self) -> usize {
        self.held.lock_ignore_poison().len()
    }

    /// How many of the move's `picked` items still stand, whole or in part, when a
    /// stop kept originals that had landed; `None` when it kept none, which leaves a
    /// plain Cancel nothing to say. Everything that isn't gone counts, the items the
    /// move never got to included: they're what the person finds in the old place.
    /// `files_in_both` says it for a folder the stop caught while it was copied, which no sweep holds yet.
    pub(super) fn still_in_place(&self, picked: usize, files_in_both: bool) -> Option<usize> {
        (self.unswept() > 0 || files_in_both).then(|| picked.saturating_sub(self.gone.load(Ordering::Relaxed)))
    }

    /// How many files the sweeps took out of their old place, the ones out of a source a stop left
    /// halfway included.
    pub(super) fn gone_files(&self) -> usize {
        let held = self.held.lock_ignore_poison();
        let halfway: usize = held.iter().map(|source| source.files_gone).sum();
        self.gone_files.load(Ordering::Relaxed) + halfway
    }

    /// How many files the held sources carry.
    fn unswept_files(&self) -> usize {
        let held = self.held.lock_ignore_poison();
        held.iter().map(|source| source.carried.file_count()).sum()
    }

    /// Whether a landed source still stands at `path`, waiting for its sweep. A chain of renames
    /// (`a → b, b → c`) lands `a` on the name `b` moved out of, which only a sweep frees.
    pub(super) fn holds(&self, path: &AppPath) -> bool {
        self.held.lock_ignore_poison().iter().any(|held| *held.source == *path)
    }

    /// Sweeps the batch when the barrier interval has gone by since the last
    /// barrier started.
    pub(super) async fn sweep_if_due(&self) -> Result<(), WriteOperationError> {
        let due = crate::rt::since(*self.last_barrier.lock_ignore_poison()) >= self.interval;
        if !due {
            return Ok(());
        }
        // ❗ One with files to compare waits for the end: a comparison takes as long as a copy, and has a
        // stage of its own.
        let compares = |held: &HeldSource| held.is_dir && self.state.both_places.any_in(&held.source);
        let waits = {
            let mut held = self.held.lock_ignore_poison();
            let (waits, goes): (Vec<_>, Vec<_>) = std::mem::take(&mut *held).into_iter().partition(compares);
            *held = goes;
            waits
        };
        let swept = self.sweep_held().await;
        self.put_back(waits);
        swept
    }

    /// One barrier, then every held source swept in copy order. Whatever this
    /// doesn't sweep stays held: the whole batch when the barrier refuses or the
    /// move was cancelled, and the failed source plus the rest after a sweep
    /// refuses one.
    pub(super) async fn sweep_held(&self) -> Result<(), WriteOperationError> {
        self.sweep_batch(None).await
    }

    /// [`Self::sweep_held`] once nothing is left to copy, so removing the originals is
    /// all the move still does: a stage of its own, over the sources that landed.
    /// `None` while a sweep runs between two copies, whose bar goes on.
    pub(super) async fn sweep_the_rest(&self) -> Result<(), WriteOperationError> {
        let landed = self.swept_files.load(Ordering::Relaxed) + self.unswept_files();
        self.sweep_batch(Some(landed)).await
    }

    /// [`Self::sweep_the_rest`], and then the files among `picked` that a stopped move left in both
    /// places (`crate::both_places`). The ones in a folder go with their folder's sweep. ❗ An original that a
    /// missing right keeps is an error, but only once all the others are through.
    pub(super) async fn sweep_everything_left(&self, picked: &[AppPathBuf]) -> Result<(), WriteOperationError> {
        self.sweep_the_rest().await?;
        let picked: HashSet<&AppPathBuf> = picked.iter().collect();
        // A folder the move left out whole keeps what's in it.
        let mut pairs = self.state.both_places.take_all();
        pairs.retain(|pair| picked.contains(&pair.original));
        let progress = self.comparing(&pairs);
        for pair in &pairs {
            match Box::pin(self.finish(&pair.original, pair, &progress)).await? {
                Finished::Stopped => return Err(WriteOperationError::cancelled()),
                Finished::BothStay => {}
                Finished::Moved => {
                    self.state.endings.source_moved_after_all(false);
                    self.gone.fetch_add(1, Ordering::Relaxed);
                    let (events, id) = (&*self.events, &self.operation_id);
                    emit_source_outcome(events, id, &pair.original, SourceVerdict::Done, true);
                }
            }
        }
        match self.state.both_places.first_refusal() {
            Some(refusal) => Err(refusal),
            None => Ok(()),
        }
    }

    fn comparing(&self, pairs: &[InBoth<AppPathBuf>]) -> ComparingProgress<'_> {
        let totals = (pairs.len(), pairs.iter().map(|pair| pair.size).sum());
        ComparingProgress::new(&*self.events, &self.state, &self.operation_id, totals)
    }

    /// Compares one file that's in both places, and takes its original if the two are the same: a move
    /// of its own, whose copy was there already. `picked`: the item the person picked, which it is or is in.
    async fn finish(
        &self,
        picked: &AppPath,
        pair: &InBoth<AppPathBuf>,
        progress: &ComparingProgress<'_>,
    ) -> Result<Finished, WriteOperationError> {
        let compared = compare(
            &self.state,
            &self.source_volume,
            &self.dest_volume,
            picked,
            pair,
            progress,
        )
        .await;
        // A stopped one isn't through, so the bar stays put.
        if !matches!(compared, Compared::Stopped) {
            progress.end(pair.size);
        }
        let (look, modified_at, lost) = match compared {
            Compared::Same {
                look,
                modified_at,
                lost,
            } => (look, modified_at, lost),
            Compared::KeepBoth => return Ok(Finished::BothStay),
            Compared::Stopped => return Ok(Finished::Stopped),
        };
        // With its drive gone, the copy that was just read is out of reach, and "already gone" says nothing.
        if let Some(error) = self.mounts.left(TransferRole::Destination) {
            return Err(error);
        }
        let held = HeldSource {
            source: pair.original.clone(),
            is_dir: false,
            carried: CarriedSource::File(Some(look)),
            skipped: HashSet::new(),
            landed: pair.copy.clone(),
            verdict: SourceVerdict::Done,
            created_files: Vec::new(),
            created_dirs: Vec::new(),
            landed_from: journal::LandedFrom::default(),
            bytes: pair.size,
            source_modified: modified_at,
            overwrote: false,
            files_gone: 0,
        };
        let removals = Removals::default();
        let swept = self.sweep_source(&held, &removals).await;
        if let Some(error) = self.mounts.left(TransferRole::Source) {
            return Err(error);
        }
        match swept {
            Ok(Swept::Through(_)) if removals.took(&held.source) => {}
            Ok(Swept::Through(_)) => return Ok(Finished::BothStay),
            Ok(Swept::Stopped) if !removals.took(&held.source) => return Ok(Finished::Stopped),
            // Someone else took it right then, and its copy is here.
            Err(e) if matches!(e.error, VolumeError::NotFound(_)) => {}
            Err(e) if !removals.took(&held.source) => {
                log::warn!(
                    target: "move",
                    "in both places: {} stays, its volume refused to remove it: {}",
                    LogPrivate::path(&held.source),
                    LogError(&e.error)
                );
                let refusal = source_not_removed(&e.path, &held.landed, e.error);
                self.state.both_places.may_not_go(refusal);
                return Ok(Finished::BothStay);
            }
            // Nobody knows whether it went, so the history has it, as for any other.
            Ok(Swept::Stopped) => {
                self.journal(&held).await;
                return Ok(Finished::Stopped);
            }
            Err(e) => {
                self.journal(&held).await;
                return Err(source_not_removed(&e.path, &held.landed, e.error));
            }
        }
        self.journal(&held).await;
        // The run that copied it stopped, so nobody heard of it yet.
        self.state.metadata_losses.note_file(lost);
        self.state.endings.finished_from_both_places();
        self.state.skips.forget(&failed_path_text(&held.source));
        Ok(Finished::Moved)
    }

    /// The two above. `stage`: how many files the closing stage counts to.
    async fn sweep_batch(&self, stage: Option<usize>) -> Result<(), WriteOperationError> {
        let batch = std::mem::take(&mut *self.held.lock_ignore_poison());
        let Some(first) = batch.first() else {
            return Ok(());
        };
        if self.state.intent().is_cancelled() {
            self.put_back(batch);
            return Err(WriteOperationError::cancelled());
        }
        // Stamped at the START: the barrier covers what was handed over before
        // it began, which is every copy in `batch`.
        *self.last_barrier.lock_ignore_poison() = crate::rt::now();
        if let Err(e) = self.dest_volume.flush_writes().await {
            log::warn!(
                target: "write_durability",
                "move_between_volumes: {} sources stay, their copies aren't proven durable (first {}): {}",
                batch.len(),
                LogPrivate::path(&first.source),
                LogError(&e)
            );
            // The refusal is the DESTINATION's, so it's mapped as one.
            let landed_at = failed_path_text(&first.landed);
            let error = WriteOperationError::SourceNotRemoved {
                path: failed_path_text(&first.source),
                cause: Box::new(map_volume_error(&landed_at, PathRole::Destination, e)),
                landed_at,
            };
            self.put_back(batch);
            return Err(error);
        }
        // An `Ok` barrier isn't proof the drive is still there: the kernel can
        // take writes moments before a cable leaves. So the mount table is asked
        // between the barrier and the first delete, destination first (a sweep
        // then would delete the only copies), as the local move does.
        let gone = [TransferRole::Destination, TransferRole::Source]
            .into_iter()
            .find_map(|role| self.mounts.left(role));
        if let Some(error) = gone {
            log::warn!(
                target: "write_durability",
                "move_between_volumes: {} sources stay, a drive left the mount table (first {})",
                batch.len(),
                LogPrivate::path(&first.source)
            );
            self.put_back(batch);
            return Err(error);
        }
        // Only now, ❌ never over a barrier that may still refuse.
        let progress = stage.map(|landed| {
            let swept = self.swept_files.load(Ordering::Relaxed);
            let operation = (&self.operation_id, WriteOperationType::Move);
            OriginalsProgress::open(&*self.events, &self.state, operation, swept, landed)
        });
        self.state.endings.an_original_went();
        let mut rest = batch.into_iter();
        while let Some(mut held) = rest.next() {
            // A cancel during a long batch keeps what it hasn't reached, and one
            // inside a source stops at its next delete (`source_sweep.rs`).
            if self.state.intent().is_cancelled() {
                self.put_back(std::iter::once(held).chain(rest).collect());
                return Err(WriteOperationError::cancelled());
            }
            let held_files = held.carried.file_count();
            // Inside a folder too: one picked folder is the everyday move.
            let before = self.swept_files.load(Ordering::Relaxed);
            let tell = |files: usize, last: &AppPath| {
                if let Some(progress) = &progress {
                    progress.tick(before + files.min(held_files), || label_of(last));
                }
            };
            let catch_up = || {
                if let Some(progress) = &progress {
                    progress.catch_up_if_paused();
                }
            };
            let removals = Removals::telling(&tell).catching_up(&catch_up);
            if let Err(e) = self.sweep_one(&mut held, &removals).await {
                self.put_back(std::iter::once(held).chain(rest).collect());
                return Err(e);
            }
            let swept = self.swept_files.fetch_add(held_files, Ordering::Relaxed) + held_files;
            if let Some(progress) = &progress {
                progress.tick(swept, || label_of(&held.source));
            }
        }
        if let Some(progress) = progress {
            progress.close(self.swept_files.load(Ordering::Relaxed));
        }
        Ok(())
    }

    /// Removes one held source from what its copy carried, then runs the steps
    /// that follow a swept source.
    async fn sweep_one(&self, held: &mut HeldSource, removals: &Removals<'_>) -> Result<(), WriteOperationError> {
        let mut swept = self.sweep_source(held, removals).await;
        // After what this move copied, which a Cancel during a long comparison then finds moved.
        let pairs = match &swept {
            Ok(Swept::Through(_)) if held.is_dir => self.state.both_places.take_in(&held.source),
            _ => Vec::new(),
        };
        let progress = self.comparing(&pairs);
        let mut any_moved = false;
        for pair in &pairs {
            match Box::pin(self.finish(&held.source, pair, &progress)).await {
                Ok(Finished::Moved) => {
                    any_moved = true;
                    held.skipped.remove(&pair.original);
                }
                Ok(Finished::BothStay) => {}
                Ok(Finished::Stopped) => {
                    swept = Ok(Swept::Stopped);
                    break;
                }
                Err(e) => {
                    self.journal_what_went(held, removals);
                    held.files_gone = removals.files_gone(&held.source, &held.carried);
                    return Err(e);
                }
            }
        }
        if any_moved {
            if matches!(held.verdict, SourceVerdict::Skipped(_)) {
                held.verdict = SourceVerdict::Done;
                self.state.endings.source_moved_after_all(true);
            }
            if !matches!(swept, Ok(Swept::Stopped)) {
                // The folders those were in may be empty now.
                swept = self.sweep_source(held, removals).await;
            }
        }
        if !matches!(swept, Ok(Swept::Through(_))) {
            // It stopped partway through a folder: what went moved, and only its
            // rows let an undo bring it home.
            self.journal_what_went(held, removals);
            held.files_gone = removals.files_gone(&held.source, &held.carried);
        }
        let swept = swept.map_err(|e| {
            // Name the file that actually refused to go, which for a folder
            // source is a leaf inside it: ❌ never `held.source`, whose own
            // `ENOTEMPTY` is only the symptom.
            log::warn!(
                target: "move",
                "move_between_volumes: source delete failed for {} (under {}) after successful copy: {}",
                LogPrivate::path(&e.path),
                LogPrivate::path(&held.source),
                LogError(&e.error)
            );
            // ❗ The copy LANDED, so the move didn't fail: say so.
            source_not_removed(&e.path, &held.landed, e.error)
        })?;
        let Swept::Through(kept) = swept else {
            return Err(WriteOperationError::cancelled());
        };
        // "Already gone" reads the same for a file this move carried and for a
        // drive that left, so it's checked before the source reads as removed.
        if kept.read_gone
            && let Some(error) = self.mounts.left(TransferRole::Source)
        {
            // What it did remove before the drive went is only at the destination now.
            self.journal_what_went(held, removals);
            held.files_gone = removals.files_gone(&held.source, &held.carried);
            return Err(error);
        }
        {
            let folder = leftover_folder_name(&held.source, held.is_dir);
            let mut left = self.left_in_source.lock_ignore_poison();
            left.note_named(folder.clone(), kept.appeared, kept.changed);
            left.note_packed(folder.clone(), 0, 0, kept.unproven, 0);
            left.note_streams_kept_in(folder, kept.for_streams);
            left.note_folders_kept(kept.folders_kept);
        }
        self.note_undated(held, &kept.undated).await;
        // What the sweep kept is what keeps the source standing: a Skip, a
        // newcomer, a change, a file nothing can vouch for, an item no path reaches, or streams that didn't
        // go along. ❌ Never inferred from "it was a move", and ❌ never a fresh probe: on an object
        // store that is a billed request per source the estimate doesn't count.
        let source_removed = kept.appeared + kept.changed + kept.unproven + kept.unreached + kept.for_streams == 0
            && held.skipped.is_empty();
        if source_removed {
            self.gone.fetch_add(1, Ordering::Relaxed);
        }
        // ❌ Never from what `kept` counts: one link that stayed can have many files behind it.
        let files_gone = if source_removed {
            held.carried.file_count()
        } else {
            removals.files_gone(&held.source, &held.carried)
        };
        self.gone_files.fetch_add(files_gone, Ordering::Relaxed);
        // Moved in full, so whatever it set aside is replaced.
        self.displaced.landed_under(&held.landed);
        emit_source_outcome(
            &*self.events,
            &self.operation_id,
            &held.source,
            held.verdict,
            source_removed,
        );
        self.journal(held).await;
        Ok(())
    }

    /// Removes what `held`'s copy carried, but for what has to stay.
    async fn sweep_source(
        &self,
        held: &HeldSource,
        removals: &Removals<'_>,
    ) -> Result<Swept, super::transfer_error::PathedVolumeError> {
        let sparing = Sparing {
            held: None,
            keeps_streams: self.keeps_streams,
            undated: None,
            skipped: &held.skipped,
            locked: &self.locked,
        };
        let (volume, source) = (&self.source_volume, &held.source);
        Box::pin(sweep_carried_source(
            &self.state,
            volume,
            source,
            &held.carried,
            sparing,
            removals,
        ))
        .await
    }

    /// Notes the originals of `held` that stay for want of a date alone, for the person to decide about,
    /// and tells the history that they never left: until they go, an undo keeps both files.
    async fn note_undated(&self, held: &HeldSource, undated: &[AppPathBuf]) {
        let (Some(notes), Some((source_volume_id, _))) = (&self.undated, &self.journal_volumes) else {
            return;
        };
        if undated.is_empty() {
            return;
        }
        let noted = notes
            .note(&self.state, &self.dest_volume, held, self.roots(held), undated)
            .await;
        journal::record_undated_originals_left(self.state.scope(), source_volume_id, &noted);
    }

    /// What this move leaves the person to decide about, once it's done with everything.
    pub(super) fn undated_originals(&self) -> Option<UndatedOriginals> {
        self.undated.as_ref()?.take_originals(&self.state)
    }

    /// Journals one swept source's leaves under the REAL volume ids: a file
    /// source as one leaf, a folder source as one leaf per copied file plus the
    /// destination folders it created after them, so their `seq` follows the
    /// contents within the subtree. No-ops without journal volumes (tests, the
    /// both-local shortcut).
    async fn journal(&self, held: &HeldSource) {
        let Some((src_vol, dst_vol)) = self.journal_volumes.as_ref() else {
            return;
        };
        let mut landed = crate::journal_landed::LandedReadBack::read_back(
            self.state.scope(),
            &*self.dest_volume,
            &held.landed,
            held.is_dir,
            &held.created_files,
        )
        .await;
        let empty = held.empty_folders();
        landed
            .read_folders(self.state.scope(), &*self.dest_volume, &empty)
            .await;
        self.record(src_vol, dst_vol, held, &held.created_files, &landed);
        self.record_folders((src_vol, dst_vol), held, &held.created_dirs, &empty, &landed);
    }

    /// Journals the part of a source that a stopped sweep had removed: each file
    /// and empty folder whose original went, and each folder the copy made that
    /// holds nothing but those, so an undo brings home exactly what moved. One still
    /// in both places never moved, so it has no row, and nor has a folder holding it.
    ///
    /// What gets a row leaves `held`, so a sweep that gets back to the source writes
    /// none of them twice.
    ///
    /// Reads nothing back from the destination, since a stop never waits on a
    /// share: its rows keep what the writes reported.
    fn journal_what_went(&self, held: &mut HeldSource, removals: &Removals<'_>) {
        let Some((src_vol, dst_vol)) = self.journal_volumes.as_ref() else {
            return;
        };
        let nothing_read = crate::journal_landed::LandedReadBack::default();
        if matches!(held.carried, CarriedSource::File(_)) {
            if removals.took(&held.source) {
                self.record(src_vol, dst_vol, held, &held.created_files, &nothing_read);
            }
            return;
        }
        let empty = held.empty_folders();
        let landed_files = std::mem::take(&mut held.created_files);
        // One nothing places gets a row: the undo's own check skips it if the
        // original is there after all.
        let original_went = |landed: &AppPath| {
            let original = held.landed_from.original_of(self.roots(held), landed);
            original.is_none_or(|original| removals.took(&original))
        };
        let (went, standing): (Vec<_>, Vec<_>) =
            landed_files.into_iter().partition(|landed| original_went(&landed.path));
        let (empty_went, empty_standing): (HashSet<_>, HashSet<_>) =
            empty.into_iter().partition(|folder| original_went(folder));
        self.record(src_vol, dst_vol, held, &went, &nothing_read);
        let mut holding: HashSet<&AppPath> = HashSet::new();
        let still_there = standing.iter().map(|file| file.path.as_app_path());
        for landed in still_there.chain(empty_standing.iter().map(|folder| folder.as_app_path())) {
            // Up to the first folder already noted: everything above it is too.
            for folder in std::iter::successors(landed.parent(), |folder| folder.parent()) {
                if !holding.insert(folder) {
                    break;
                }
            }
        }
        if !went.is_empty() || !empty_went.is_empty() {
            let created_dirs = std::mem::take(&mut held.created_dirs);
            let (moved, kept): (Vec<_>, Vec<_>) = created_dirs
                .into_iter()
                .partition(|dir| !holding.contains(dir.as_app_path()) && !empty_standing.contains(dir));
            self.record_folders((src_vol, dst_vol), held, &moved, &empty_went, &nothing_read);
            held.created_dirs = kept;
        }
        held.created_files = standing;
    }

    /// One row per folder of `folders`, which `held`'s copy made. Most go once they're empty
    /// again. One of `empty` has no file to bring it home, so its row names where it came from.
    fn record_folders(
        &self,
        (src_vol, dst_vol): (&VolumeId, &VolumeId),
        held: &HeldSource,
        folders: &[AppPathBuf],
        empty: &HashSet<AppPathBuf>,
        landed: &crate::journal_landed::LandedReadBack,
    ) {
        let scope = self.state.scope();
        let mut made_here = Vec::new();
        for folder in folders {
            let original = (empty.contains(folder))
                .then(|| held.landed_from.original_of(self.roots(held), folder))
                .flatten();
            match original {
                Some(original) => {
                    let node = landed.node(folder);
                    journal::record_moved_empty_folder(scope, (src_vol, &original), (dst_vol, folder), node);
                }
                None => made_here.push(folder.clone()),
            }
        }
        journal::record_created_dirs_on(scope, dst_vol, &made_here);
    }

    /// Where `held` came from and landed, which places every row under it.
    fn roots<'h>(&self, held: &'h HeldSource) -> TransferRoots<'h> {
        TransferRoots {
            source: &held.source,
            source_namer: self.source_volume.namer(),
            dest: &held.landed,
        }
    }

    /// One row per landed file of `held` among `files`, each naming its own original.
    fn record(
        &self,
        src_vol: &VolumeId,
        dst_vol: &VolumeId,
        held: &HeldSource,
        files: &[WrittenFile<AppPathBuf>],
        landed: &crate::journal_landed::LandedReadBack,
    ) {
        journal::record_volume_transfer_source(
            self.state.scope(),
            src_vol,
            self.source_volume.namer(),
            &held.source,
            dst_vol,
            &held.landed,
            held.is_dir,
            files,
            (!held.is_dir).then_some(held.bytes as i64),
            held.source_modified,
            landed,
            held.overwrote,
            &held.landed_from,
        );
    }

    /// Returns unswept sources to the front of the queue, in copy order.
    fn put_back(&self, mut unswept: Vec<HeldSource>) {
        let mut held = self.held.lock_ignore_poison();
        unswept.append(&mut held);
        *held = unswept;
    }
}
