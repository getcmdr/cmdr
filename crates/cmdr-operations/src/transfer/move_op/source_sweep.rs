//! Phase 4 of the cross-filesystem move: removing the originals.
//!
//! The sweep deletes a LEDGER, never a tree. Its input is the set of source
//! files the staging copy actually landed at the destination, plus the
//! directories the scan saw; it removes exactly those, closing every directory
//! with `fs::remove_dir`. Anything else in the source — a download that finished
//! while the move ran, an original a Skip left standing — turns that call into an
//! `ENOTEMPTY` the sweep honors: the directory stays, the item stays, and the
//! operation reports what it left.
//!
//! Each ledger entry also carries what its original looked like right before
//! the copy read it (`read_as.rs`). An original that no longer matches was
//! saved over after the copy started, so the destination holds the old bytes
//! and the source holds the only copy of the new ones: it stays, and the
//! operation reports it beside what appeared.
//!
//! An original that would lose data the destination's drive can't store stays too,
//! unless the person confirmed with the warning about it on screen
//! (`SourceSweep::sparing_streams`, #2325).
//!
//! ❌ Never reach for `remove_dir_all` here. The source is the only other copy of
//! the data until Phase 3 lands and Phase 4 runs, and a recursive delete acts on
//! what is on disk NOW rather than on what this move carried.

use cmdr_fs::disk as fs;
use cmdr_operation_log::types::OperationId;
use std::collections::{HashMap, HashSet};

use cmdr_fs::apple_double::SidecarRule;
use cmdr_fs::dir_read::remove_empty_dir;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::os_error::OsErrorClass;
use cmdr_fs::os_junk_files::OsJunkFiles;
use cmdr_operation_log::store::FileLook;
use cmdr_operation_log::types::SkipReason;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::both_places::{Finished, InBoth};
use crate::comparing_progress::ComparingProgress;
use crate::endings::NotLanded;
use crate::error_classification::IoResultExt;
use crate::event_sinks::OperationEventSink;
use crate::locked_sources::LockedPlan;
use crate::mounted_dates::{MountedDates, Settled};
use crate::removal::{Stamp, StillThe};
use crate::scan_source_tracker::shared_reason;
use crate::state::ScanResult;
use crate::state::WriteOperationState;
use crate::transfer::left_in_source::junk_delete_refused;
use crate::transfer_sides::{MoveSourceCounts, TransferSide};
use crate::types::{
    CancelRollback, OriginalsStillInPlace, SourceItemOutcome, WriteCancelledEvent, WriteOperationError,
    WriteOperationType, WriteSourceItemDoneEvent,
};
use crate::validation::is_real_directory;

use super::super::left_in_source::LeftInSource;
use super::super::originals_progress::{OriginalsProgress, SweptFiles};
use super::both_places::{Compared, InBothPlaces, compare, journal_finished, leads_there};
use super::read_as::ReadAs;
use cmdr_fs::file_identity::device_of;

/// One source file this move staged, and what it looked like when the copy
/// read it.
pub(super) struct LandedOriginal {
    pub(super) path: PathBuf,
    /// Where the copy put it, in the staging folder.
    pub(super) staged: PathBuf,
    /// `None` when the stat before the copy failed: nothing proves the original
    /// is still what landed, so the sweep keeps it.
    pub(super) read_as: Option<ReadAs>,
    /// The sweep removed it.
    pub(super) gone: Cell<bool>,
}

/// What the sweep may remove under one top-level source.
pub(super) struct SweptSource {
    /// The source files this move staged and landed. Removed with
    /// `local_disk::remove_leaf`, which removes a link itself rather than following it, unless
    /// the original changed after its copy started.
    landed_files: Vec<LandedOriginal>,
    /// The scanned directories under this source, deepest first, the source
    /// itself last. Each goes through `remove_dir`.
    scanned_dirs: Vec<PathBuf>,
}

/// Exactly what the source sweep may remove, and how it tells a leftover from
/// something it kept on purpose.
pub(super) struct SourceSweep {
    /// One entry per top-level source, in the caller's `sources` order.
    per_source: Vec<SweptSource>,
    /// Every path the scan saw. What the sweep meets that is NOT in here
    /// arrived after the scan, and is what the completion event counts.
    scanned_paths: HashSet<PathBuf>,
    /// Originals a Skip left standing: whole top-level sources, and per-child
    /// paths inside a directory merge, each with why. Never in `landed_files` either, so this
    /// only decides what the sweep SAYS about a source, not what it removes.
    skipped: HashMap<PathBuf, NotLanded>,
    /// What the scan left out itself (`ScanResult::unwalked`), and the folders it couldn't
    /// open (`ScanResult::unreadable`): no newcomer, and never looked into.
    left_by_the_scan: HashSet<PathBuf>,
    /// Where the move landed, when nobody was warned about extra data streams its
    /// drive can't store: an original that would lose some stays.
    streams_unwarned_at: Option<PathBuf>,
    /// What a stopped move left in both places, each still in `skipped`, and those of them this sweep
    /// finished (`both_places.rs`).
    in_both: InBothPlaces,
    finished: RefCell<HashSet<PathBuf>>,
    /// The folders that hold one of those whose original stays. ❗ They can't be empty, and a folder nobody may
    /// change refuses to give one up before anybody looks whether it is, which would end the move there.
    holds_one: RefCell<HashSet<PathBuf>>,
}

impl SourceSweep {
    /// Plans the sweep from what Phase 2 staged (`landed_files`, already free of
    /// anything a later Skip discarded), the scan behind it, and the Skips both
    /// phases recorded.
    pub(super) fn plan(
        sources: &[PathBuf],
        landed_files: Vec<LandedOriginal>,
        scan_result: &ScanResult,
        skipped: HashMap<PathBuf, NotLanded>,
    ) -> Self {
        // Deepest first, so a parent is only tried once its children are gone.
        // `ScanResult.dirs` comes out of the walker in discovery order, and a
        // seeded preview can carry any order at all, so the sweep sorts rather
        // than trusting one.
        //
        // A folder at or under a Skip stays out: it holds what the Skip kept,
        // and an EMPTY one would otherwise go though it never landed.
        let mut scanned_dirs: Vec<PathBuf> = scan_result
            .dirs
            .iter()
            .filter(|dir| skipped.is_empty() || !dir.ancestors().any(|ancestor| skipped.contains_key(ancestor)))
            .cloned()
            .collect();
        scanned_dirs.sort_by_key(|dir| std::cmp::Reverse(dir.components().count()));

        let mut per_source: Vec<SweptSource> = sources
            .iter()
            .map(|source| SweptSource {
                landed_files: Vec::new(),
                scanned_dirs: scanned_dirs
                    .iter()
                    .filter(|dir| dir.starts_with(source))
                    .cloned()
                    .collect(),
            })
            .collect();
        for (index, source) in sources.iter().enumerate() {
            // The source itself closes its own list. An ordinary scan already
            // names it; a seeded preview may not, and a directory that never
            // gets the chance to go would report itself left behind.
            if fs::is_dir(source) && !per_source[index].scanned_dirs.iter().any(|dir| dir == source) {
                per_source[index].scanned_dirs.push(source.clone());
            }
        }
        for original in landed_files {
            if let Some(index) = sources.iter().position(|source| original.path.starts_with(source)) {
                per_source[index].landed_files.push(original);
            }
        }

        let scanned_paths = scan_result
            .files
            .iter()
            .map(|file| file.path.clone())
            .chain(scan_result.dirs.iter().cloned())
            .collect();

        Self {
            per_source,
            scanned_paths,
            skipped,
            left_by_the_scan: scan_result
                .unwalked()
                .chain(scan_result.unreadable.iter().map(|folder| &folder.path))
                .cloned()
                .collect(),
            streams_unwarned_at: None,
            in_both: InBothPlaces::default(),
            finished: RefCell::default(),
            holds_one: RefCell::default(),
        }
    }

    /// Finishes these too, each once it's compared with its copy.
    pub(super) fn finishing(mut self, in_both: InBothPlaces) -> Self {
        self.in_both = in_both.without_kept_folders(&self.skipped);
        self
    }

    /// Keeps every original that would lose extra data streams at `destination`, asked
    /// right before each goes. For a move the person confirmed unwarned.
    pub(super) fn sparing_streams(mut self, destination: &Path) -> Self {
        self.streams_unwarned_at = Some(destination.to_path_buf());
        self
    }

    /// The originals whose copies landed and that the sweep didn't remove, as the move read them. An
    /// undo keeps one of those and takes its copy, once it has seen that neither changed.
    pub(super) fn left_standing(&self) -> impl Iterator<Item = (&Path, FileLook)> {
        let landed = self.per_source.iter().flat_map(|source| &source.landed_files);
        landed
            .filter(|original| !original.gone.get())
            .filter_map(|original| Some((original.path.as_path(), original.read_as?.look)))
    }

    /// `original`, which is `source` or in it, is in both places still.
    fn note_stays(&self, source: &Path, original: &Path) {
        if fs::symlink_metadata(original).is_ok() {
            let folders = original.ancestors().skip(1);
            let folders = folders.take_while(|folder| folder.starts_with(source));
            self.holds_one.borrow_mut().extend(folders.map(Path::to_path_buf));
        }
    }

    /// Whether `original` has to stay for its streams.
    fn spares(&self, state: &WriteOperationState, original: &Path) -> bool {
        self.streams_unwarned_at
            .as_ref()
            .is_some_and(|destination| state.destination_streams.would_lose(destination, original))
    }
}

/// The originals of one top-level source the sweep left, each once. They keep their folders (`ENOTEMPTY`).
// DEFAULT-OK: zero is "kept nothing yet", true of a source it hasn't begun.
#[derive(Debug, Default, PartialEq, Eq)]
struct KeptOriginals {
    /// Changed after their copy started.
    changed: u32,
    /// Nothing differs, but without a date nothing would show a save.
    unproven: u32,
    /// Would lose extra data streams nobody was warned about, and how many of those are folders.
    for_streams: u32,
    folders_for_streams: u32,
}

impl SourceSweep {
    /// How a `source` that still stands ended: failed, when anything of it did.
    fn kept_outcome(&self, source: &Path) -> SourceItemOutcome {
        let mut failed = self.skipped.iter().filter(|(_, why)| **why == NotLanded::FAILED);
        match failed.any(|(kept, _)| kept.starts_with(source)) {
            true => SourceItemOutcome::Failed,
            false => SourceItemOutcome::Skipped,
        }
    }

    /// Why `source` stayed, when everything the move left out of it has one reason.
    fn kept_reason(&self, source: &Path) -> Option<SkipReason> {
        // Left out itself, so its own reason holds for all of it. ❌ Never the walk below for each of
        // these: "Skip all" over thousands of files would compare every one with every other.
        if let Some(why) = self.skipped.get(source) {
            return why.reason();
        }
        shared_reason(
            self.skipped
                .iter()
                .filter(|(kept, _)| kept.starts_with(source) && !self.finished.borrow().contains(*kept))
                .map(|(_, &why)| why),
        )
    }
}

/// Why the sweep stopped, and how many originals it had removed by then.
///
/// The counts ride out with the error because nobody upstream can work them out
/// afterwards: what the user needs to hear is which of their files are still in
/// the source folder.
#[derive(Debug)]
pub(super) struct SweepStopped {
    /// Boxed: the sweep answers it per item, and it's the largest thing it can say.
    pub(super) error: Box<WriteOperationError>,
    /// `None` for a stop that speaks for itself (a cancel, which emits its own
    /// event with its own tally).
    pub(super) counts: Option<MoveSourceCounts>,
}

/// The source volume, asked before the sweep may read a missing file as one it
/// already carried.
///
/// ❗ This is the whole reason the sweep knows about drives: every "already
/// gone" answer in this file is a `NotFound` or a failed stat, and a drive
/// that LEFT answers exactly the same way. Without the question, a pulled cable
/// mid-sweep reads as "the move took all of these" and the remaining originals
/// are reported deleted while they sit safely on a drive in someone's hand.
struct SourceDrive<'a> {
    side: Option<&'a TransferSide>,
}

impl SourceDrive<'_> {
    /// The error to stop on when the mount table says the source drive has left,
    /// `None` while it's still there — and `None` when the table can't be read,
    /// because a guess is not evidence.
    fn left(&self, path: &Path) -> Option<WriteOperationError> {
        self.side
            .filter(|side| side.has_left())
            .map(|_| WriteOperationError::DeviceDisconnected {
                path: crate::wire_paths::engine_text(path),
                side: None,
            })
    }
}

/// The stop, with the source tally as it stands: removed, and everything else.
fn stop(error: WriteOperationError, originals_removed: usize, sources_total: usize) -> SweepStopped {
    SweepStopped {
        error: Box::new(error),
        counts: Some(MoveSourceCounts {
            removed: originals_removed as u32,
            left: sources_total.saturating_sub(originals_removed) as u32,
        }),
    }
}

/// Deletes the originals after a successful cross-FS copy+rename, removing only
/// what the move actually landed at the destination.
///
/// A whole top-level source in the skip set (single-file / type-mismatch Skip)
/// is left untouched. Everything else is swept from the ledger: the landed files
/// go, then the scanned directories under the source, deepest first, each via
/// `remove_dir`, except an original that changed after its copy started. A
/// source that survives the sweep — because a Skip kept a child, something
/// arrived after the scan, or an original changed — ends on `Skipped` with
/// `source_removed: false`, so the pane keeps it selected and the search
/// snapshot keeps its row.
///
/// ## Why this phase reports progress
///
/// It is the last real work of the move and it is unbounded: however many files
/// and directories the move carried, over however large a tree. Running it
/// silently left the frontend on the copy phase's last tick, `files_done ==
/// files_total`, so the dialog read 100% (and "Paused" over a full bar if the
/// user parked it here) with the whole sweep still ahead — the exact "looks
/// finished when it isn't" the honest-progress principle forbids.
///
/// It counts the files it may remove, from inside a folder too: one picked folder
/// of 300 files would sit at "0 / 1" all along. Bytes stay zero throughout — nothing is transferred — which is how
/// the readout knows to drop its size bar rather than freeze it at whatever the
/// copy left.
///
/// ## What a stop here reports
///
/// Nothing is reversed and nothing can be: the copy is across a filesystem
/// boundary already, so `outcome` is `NotRolledBack`. But the state this leaves
/// is worth a sentence — the whole copy landed and was flushed before the sweep
/// began, some originals are gone for good, and the rest are duplicates of files
/// that now live at the destination. So the cancel carries
/// `originals_still_in_place`: the sources the sweep never reached, plus the ones
/// it went past that still stand (a Skip, or one that keeps something: a changed
/// file, a newcomer, an original that would lose its streams), all of which the
/// user still has in the source folder, and how many files those are.
pub(super) fn delete_sources_after_move(
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    state: &Arc<WriteOperationState>,
    sources: &[PathBuf],
    sweep: &SourceSweep,
    locked: &LockedPlan,
) -> Result<LeftInSource, SweepStopped> {
    let drive = SourceDrive {
        side: state.sides.as_ref().map(|sides| &sides.source),
    };
    let sources_total = sources.len();
    let mut sources_done = 0usize;
    // Top-level originals this sweep has actually unlinked, counted from what
    // the disk says afterwards rather than from what the move intended.
    let mut originals_removed = 0usize;
    // Originals the sweep has gone past that still stand, whole or in part.
    // A stop has to count these alongside the ones it never reached: both are
    // still sitting in the user's source folder.
    let mut originals_spared = 0usize;
    let mut leftovers = LeftInSource::default();
    let files = SweptFiles::default();
    let cancelled = |still_in_place: usize| {
        state.endings.only_went(files.gone.get());
        events.emit_cancelled(WriteCancelledEvent {
            operation_id: operation_id.to_string(),
            operation_type: WriteOperationType::Move,
            not_transferred: state.carry_on.not_transferred(),
            files_processed: state.endings.moved(),
            // No reversal, and none is possible: the copy is already across
            // a filesystem boundary. What the report CAN say is where the
            // user's files are — the whole copy landed and was flushed
            // before this phase began, and these originals are still in
            // their old place. ❌ Never emit a bare `none()` here: the
            // readout renders that as SILENCE, and every original the sweep
            // already reached is gone for good.
            rollback: CancelRollback::none().with_originals_still_in_place(OriginalsStillInPlace::counted(
                still_in_place,
                state.endings.moved(),
                state.endings.files_still_in_place(),
            )),
        });
        SweepStopped {
            error: Box::new(WriteOperationError::cancelled()),
            counts: None,
        }
    };
    let stop = |error, originals_removed| {
        state.endings.only_went(files.gone.get());
        stop(error, originals_removed, sources_total)
    };
    let files_total: usize = sweep.per_source.iter().map(|source| source.landed_files.len()).sum();
    let progress = OriginalsProgress::open(events, state, (operation_id, WriteOperationType::Move), 0, files_total);
    let comparing = ComparingProgress::new(events, state, operation_id, sweep.in_both.totals());
    let finish_in = |source: &Path| finish_in_both(sweep, source, state, &drive, locked, &comparing);

    for (index, source) in sources.iter().enumerate() {
        // The cooperative boundary, like every other loop in the engine. The
        // destination is already durable by now, so parking here holds the
        // originals in place, which is exactly what a paused move should look
        // like. Inside a source, `remove_landed` asks again before each file.
        if progress.stop_or_park_sync() {
            return Err(cancelled(sources_total - sources_done + originals_spared));
        }

        // A whole top-level source skipped on a file / type-mismatch conflict:
        // leave the original exactly where it is, and say so. The staging phase
        // already reported this source as `Done` (it staged fine); this later
        // event is the operation's real verdict on it, which is why the LAST
        // event a source gets is the one that counts (`SourceItemOutcome`).
        if sweep.skipped.contains_key(source) {
            // One that's in both places goes after all, once it's compared.
            let finished = finish_in(source).map_err(|error| stop(error, originals_removed))?;
            if finished.stopped {
                return Err(cancelled(sources_total - sources_done + originals_spared));
            }
            if finished.moved > 0 {
                state.endings.source_moved_after_all(false);
                events.emit_source_item_done(WriteSourceItemDoneEvent {
                    operation_id: operation_id.to_string(),
                    source_path: crate::wire_paths::engine_text(source),
                    source_removed: true,
                    outcome: SourceItemOutcome::Done,
                    skip_reason: None,
                });
                originals_removed += 1;
                sources_done += 1;
                continue;
            }
            events.emit_source_item_done(WriteSourceItemDoneEvent {
                operation_id: operation_id.to_string(),
                source_path: crate::wire_paths::engine_text(source),
                source_removed: false,
                outcome: match sweep.skipped.get(source) {
                    Some(&NotLanded::FAILED) => SourceItemOutcome::Failed,
                    _ => SourceItemOutcome::Skipped,
                },
                skip_reason: sweep.kept_reason(source),
            });
            // Counted anyway: the bar measures how far through the sources the
            // sweep has got, and a deliberate skip is as finished with as a
            // deletion. Leaving it out would strand the bar short of full.
            sources_done += 1;
            originals_spared += 1;
            continue;
        }

        // A source that isn't there is ordinarily one this move already carried
        // (a retry, a sync client). On a drive that LEFT it means nothing of the
        // kind, so the drive is asked before that reading is acted on.
        let source_present = fs::symlink_metadata(source).is_ok();
        if !source_present && let Some(error) = drive.left(source) {
            return Err(stop(error, originals_removed));
        }
        if source_present {
            let landed = &sweep.per_source[index];
            let stops = || progress.stop_or_park_sync();
            let spares = |original: &Path| sweep.spares(state, original);
            let dealt_with = |original: &Path, went: bool| {
                files.note(went);
                progress.tick(files.dealt.get(), || name_of(original));
            };
            let finish_pairs = || {
                let finished = finish_in(source)?;
                // Nothing else of it landed, so it was counted as left out whole.
                if finished.moved > 0 && landed.landed_files.is_empty() {
                    state.endings.source_moved_after_all(true);
                }
                Ok(finished.stopped)
            };
            let kept = match remove_landed(
                landed,
                &drive,
                locked,
                state.os_junk,
                &stops,
                &spares,
                &dealt_with,
                &finish_pairs,
                &|dir| sweep.holds_one.borrow().contains(dir),
                &state.mounted_dates,
            ) {
                Ok(Emptied::Through(kept)) => kept,
                // Halfway through it, so it still counts.
                Ok(Emptied::Stopped) => return Err(cancelled(sources_total - sources_done + originals_spared)),
                Err(error) => return Err(stop(error, originals_removed)),
            };

            // Whatever is still standing here was never carried to the
            // destination. `source_removed` is the vanished-path contract, so it
            // reports what the disk says rather than what the move intended.
            let source_removed = fs::symlink_metadata(source).is_err();
            if source_removed && let Some(error) = drive.left(source) {
                return Err(stop(error, originals_removed));
            }
            if source_removed {
                originals_removed += 1;
            }
            let mut skip_reason = None;
            if !source_removed {
                originals_spared += 1;
                let appeared = count_unscanned_entries(
                    source,
                    &sweep.scanned_paths,
                    &sweep.left_by_the_scan,
                    &SidecarRule::new(),
                    state.os_junk,
                );
                let is_folder = is_real_directory(source);
                leftovers.note(source, is_folder, appeared, kept.changed);
                leftovers.note_unproven(source, is_folder, kept.unproven);
                leftovers.note_streams_kept(source, is_folder, kept.for_streams, kept.folders_for_streams);
                if appeared == 0 && kept == KeptOriginals::default() {
                    skip_reason = sweep.kept_reason(source);
                }
            }
            events.emit_source_item_done(WriteSourceItemDoneEvent {
                operation_id: operation_id.to_string(),
                source_path: crate::wire_paths::engine_text(source),
                source_removed,
                outcome: if source_removed {
                    SourceItemOutcome::Done
                } else {
                    sweep.kept_outcome(source)
                },
                skip_reason,
            });
        } else {
            // Somebody took all of it, and the destination has it.
            for _ in &sweep.per_source[index].landed_files {
                files.note(true);
            }
        }

        sources_done += 1;
        progress.tick(files.dealt.get(), || name_of(source));
    }
    progress.close(files.dealt.get());
    // Everything else is through, so what's left is what the person has to put right (`BothPlaces::may_not_go`).
    if let Some(refusal) = state.both_places.first_refusal() {
        return Err(stop(refusal, originals_removed));
    }

    Ok(leftovers)
}

/// How finishing the files in both places went, in one source.
struct FinishedIn {
    moved: usize,
    stopped: bool,
}

/// Finishes the files that are `source` or in it, and that a stopped move left in both places.
fn finish_in_both(
    sweep: &SourceSweep,
    source: &Path,
    state: &Arc<WriteOperationState>,
    drive: &SourceDrive<'_>,
    locked: &LockedPlan,
    comparing: &ComparingProgress<'_>,
) -> Result<FinishedIn, WriteOperationError> {
    let mut finished = FinishedIn {
        moved: 0,
        stopped: false,
    };
    for pair in sweep.in_both.take_in(source) {
        match finish_one(sweep, source, &pair, state, drive, locked, comparing)? {
            Finished::BothStay => sweep.note_stays(source, &pair.original),
            Finished::Stopped => {
                finished.stopped = true;
                break;
            }
            Finished::Moved => {
                finished.moved += 1;
                journal_finished(state, &pair);
                state.endings.finished_from_both_places();
                state.skips.forget(&crate::wire_paths::engine_text(&pair.original));
                sweep.finished.borrow_mut().insert(pair.original);
            }
        }
    }
    Ok(finished)
}

/// Compares one file that's in both places, and removes its original when the two are the same, by what
/// every original here is asked before it goes.
fn finish_one(
    sweep: &SourceSweep,
    source: &Path,
    pair: &InBoth<PathBuf>,
    state: &Arc<WriteOperationState>,
    drive: &SourceDrive<'_>,
    locked: &LockedPlan,
    comparing: &ComparingProgress<'_>,
) -> Result<Finished, WriteOperationError> {
    match compare(state, source, pair, comparing) {
        Compared::Same => {}
        Compared::KeepBoth => return Ok(Finished::BothStay),
        Compared::Stopped => return Ok(Finished::Stopped),
    }
    // With its drive gone, the copy that was just read is out of reach.
    if let Some(sides) = state.sides.as_ref()
        && sides.destination.has_left()
    {
        return Err(WriteOperationError::DeviceDisconnected {
            path: crate::wire_paths::engine_text(&sides.destination.root),
            side: None,
        });
    }
    if sweep.spares(state, &pair.original) {
        return Ok(Finished::BothStay);
    }
    // ❗ Once more, after the questions above: a file that took the link's name is the only one there is.
    if let Some(leads_to) = &pair.link_to
        && !leads_there(&pair.original, leads_to)
    {
        return Ok(Finished::BothStay);
    }
    let unlocked = locked.unlock(&pair.original);
    match remove_landed_file(&pair.original, drive) {
        Ok(()) => {
            unlocked.gone();
            Ok(Finished::Moved)
        }
        Err(gone @ WriteOperationError::DeviceDisconnected { .. }) => Err(gone),
        Err(e) => {
            log::warn!(
                target: "move",
                "in both places: {} stays, it can't be removed: {}",
                LogPrivate::file_path(&pair.original),
                LogError(&e)
            );
            state.both_places.may_not_go(e);
            Ok(Finished::BothStay)
        }
    }
}

fn name_of(path: &Path) -> Option<String> {
    path.file_name().map(|name| name.to_string_lossy().into_owned())
}

/// How removing one top-level source's landed files ended.
#[derive(Debug, PartialEq, Eq)]
enum Emptied {
    /// It went through all of them, and kept these.
    Through(KeptOriginals),
    /// A Cancel stopped it before a file, so part of the source still stands.
    Stopped,
}

/// Removes one top-level source's landed files, then the directories that held
/// them, deepest first. Nothing here recurses over what is on disk: the lists
/// were fixed when the copy phase ended.
///
/// `stops` is asked right before each file is looked at, and parks a Pause there: a
/// folder can hold a million of them, and nothing goes after a Cancel (#2277). The
/// stat that decides whether a file goes comes after it, so a save during a Pause
/// still keeps its file. ❌ Not asked before the directories: they go only once
/// they're empty, and one left standing would count as an original still in place.
///
/// `spares` says whether an original has to stay for its streams, asked right before
/// it goes. A folder is asked about itself, and only counts when nothing in it
/// stays anyway.
///
/// `dealt_with` hears of each file once the sweep is through with it, and whether it went.
///
/// `finish_pairs` finishes what a stopped move left in both places in here, once this move's own files
/// went, and answers whether a Cancel stopped it. The folders come after it, since those files hold them, but for
/// the ones that `holds_a_pair` knows to hold one still.
///
/// What the person agreed to unlock (`locked`) is unlocked right before it goes:
/// a Locked folder first, so its children can leave it (and locked again if it
/// stays), a Locked file right before its unlink. Its copy already landed
/// Locked, so nothing goes back on at the destination.
#[allow(
    clippy::too_many_arguments,
    reason = "one caller, which hands over the questions the loop asks about each file"
)]
fn remove_landed(
    swept: &SweptSource,
    drive: &SourceDrive<'_>,
    locked: &LockedPlan,
    os_junk: OsJunkFiles,
    stops: &dyn Fn() -> bool,
    spares: &dyn Fn(&Path) -> bool,
    dealt_with: &dyn Fn(&Path, bool),
    finish_pairs: &dyn Fn() -> Result<bool, WriteOperationError>,
    holds_a_pair: &dyn Fn(&Path) -> bool,
    dates: &MountedDates,
) -> Result<Emptied, WriteOperationError> {
    let opened: Vec<_> = swept
        .scanned_dirs
        .iter()
        .filter(|dir| locked.unlocks(dir))
        .map(|dir| (dir, locked.unlock(dir)))
        .collect();
    let mut kept = KeptOriginals::default();
    for original in &swept.landed_files {
        if stops() {
            return Ok(Emptied::Stopped);
        }
        match compare_since_copy(original, dates)? {
            StillThe::Same => {}
            StillThe::Changed => {
                kept.changed += 1;
                dealt_with(&original.path, false);
                continue;
            }
            StillThe::CantTell => {
                kept.unproven += 1;
                dealt_with(&original.path, false);
                continue;
            }
        }
        if spares(&original.path) {
            kept.for_streams += 1;
            dealt_with(&original.path, false);
            continue;
        }
        let unlocked = locked.unlock(&original.path);
        remove_landed_file(&original.path, drive)?;
        original.gone.set(true);
        unlocked.gone();
        dealt_with(&original.path, true);
    }
    if finish_pairs()? {
        return Ok(Emptied::Stopped);
    }
    for dir in &swept.scanned_dirs {
        if holds_a_pair(dir) {
            continue;
        }
        if spares(dir) {
            let for_its_own = u32::from(holds_only_junk(dir, os_junk));
            kept.for_streams += for_its_own;
            kept.folders_for_streams += for_its_own;
            continue;
        }
        remove_swept_dir(dir, drive, os_junk)?;
    }
    for (dir, unlocked) in opened {
        if fs::symlink_metadata(dir).is_err() {
            unlocked.gone();
        }
    }
    Ok(Emptied::Through(kept))
}

/// Whether the original is still what its copy read. A stamp that couldn't be taken
/// counts as changed. A missing original doesn't: `remove_landed_file` owns what a `NotFound` means, drive and all.
/// Any other failed stat stops the sweep rather than deleting a file it
/// couldn't look at. One on a mounted share that won't open can't tell, for a save may not show yet.
///
/// A save that lands between this stat and the unlink after it still goes
/// unseen; POSIX has no compare-and-unlink, and the window is two syscalls wide
/// rather than the whole copy.
fn compare_since_copy(original: &LandedOriginal, dates: &MountedDates) -> Result<StillThe, WriteOperationError> {
    if dates.settle(&original.path) == Settled::Refused {
        return Ok(StillThe::CantTell);
    }
    match fs::symlink_metadata(&original.path) {
        Ok(metadata) => Ok(original.read_as.map_or(StillThe::Changed, |before| {
            before.stamp.compare(&Stamp::of_stat(&original.path, &metadata))
        })),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(StillThe::Same),
        Err(e) => Err(e).with_path(&original.path),
    }
}

/// Removes one landed source file or link, itself (`local_disk::remove_leaf`): a
/// link goes as a link and whatever it points at is left alone. On Windows a
/// folder link (a junction, a folder symlink) takes `RemoveDirectoryW`, since
/// `DeleteFileW` refuses it as access denied (#1394). A file already
/// gone is a success: something else removed it, and the destination has it —
/// unless the drive holding it has left, where the same `NotFound` means the
/// mount is gone and the file is fine.
///
/// A lock the OS would unlink through (Windows' read-only file,
/// `local_disk::locked_against_removal`) stops the sweep as `FileLocked`, the way
/// macOS's `unlink` refuses a Locked file: a Move anyway already cleared it right
/// before this call, so one still wearing it had no consent (it turned read-only
/// after the question), and it stays beside its copy.
fn remove_landed_file(path: &Path, drive: &SourceDrive<'_>) -> Result<(), WriteOperationError> {
    if crate::local_disk::locked_against_removal(path) {
        return Err(WriteOperationError::FileLocked {
            path: crate::wire_paths::engine_text(path),
        });
    }
    match crate::local_disk::remove_leaf(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => match drive.left(path) {
            Some(vanished) => Err(vanished),
            None => Ok(()),
        },
        Err(e) => Err(e).with_path(path),
    }
}

/// Removes one swept directory, and only if it is empty. A directory still
/// holding something is the sweep working as intended, not a failure: the
/// something was never copied to the destination, so it stays where it is. ❗ A lone `._` file
/// counts, which the kernel's own `rmdir` would take along ([`remove_empty_dir`]).
fn remove_swept_dir(dir: &Path, drive: &SourceDrive<'_>, os_junk: OsJunkFiles) -> Result<(), WriteOperationError> {
    let Ok(metadata) = fs::symlink_metadata(dir) else {
        // Already gone — or the whole mount is, which is not the same thing.
        return match drive.left(dir) {
            Some(vanished) => Err(vanished),
            None => Ok(()),
        };
    };
    if metadata.file_type().is_symlink() {
        // A link the scan walked through is still a link on disk. Unlink it;
        // `remove_dir` would either refuse (ENOTDIR) or act through the link.
        return remove_landed_file(dir, drive);
    }
    match remove_empty_dir(dir) {
        Ok(()) => Ok(()),
        // Still holding something the move never carried: the sweep working as
        // intended, and nothing to do with a drive.
        Err(e) if e.kind() == std::io::ErrorKind::DirectoryNotEmpty => {
            remove_husk(dir, os_junk).with_path(dir)?;
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => match drive.left(dir) {
            Some(vanished) => Err(vanished),
            None => Ok(()),
        },
        Err(e) => Err(e).with_path(dir),
    }
}

/// Finishes a folder the move carried that `remove_dir` found not empty: when
/// all it still holds is OS junk files the move left out (#314, #1305), they were
/// that folder's own droppings (`.DS_Store`, `Thumbs.db`, …), so they
/// go with it, and so does the folder. ❌ Never a husk folder in the source.
///
/// Anything else in there (a newcomer, a Skip) keeps the folder AND its OS junk
/// files: the folder stays, and its metadata still describes it. Under `Include`
/// the scan carried those files, so this never runs on one it left behind.
///
/// A junk file the OS won't let go of (`left_in_source::junk_delete_refused`:
/// Explorer holding `Thumbs.db`, an open `.nfs*`) stays, and so does its
/// folder, with no error: the move took everything the person wanted moved.
fn remove_husk(dir: &Path, os_junk: OsJunkFiles) -> std::io::Result<()> {
    remove_husk_with(dir, os_junk, |file| fs::remove_file(file))
}

/// [`remove_husk`] with the unlink as a seam, so a test can make the OS refuse
/// it on any OS.
pub(super) fn remove_husk_with(
    dir: &Path,
    os_junk: OsJunkFiles,
    remove_file: impl Fn(&Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    if os_junk == OsJunkFiles::Include {
        return Ok(());
    }
    let mut husk = Vec::new();
    for entry in cmdr_fs::dir_read::read_dir(dir)? {
        let entry = entry?;
        let is_directory = entry.file_type().is_ok_and(|kind| kind.is_dir());
        if !os_junk.leaves_out(&entry.file_name(), is_directory) {
            return Ok(());
        }
        husk.push(entry.path());
    }
    let mut held = false;
    for file in &husk {
        match remove_file(file) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) if junk_delete_refused(OsErrorClass::of_io(&e)) => {
                log::info!(
                    "move sweep: the OS kept a skipped junk file ({class:?}), so its folder stays",
                    class = OsErrorClass::of_io(&e)
                );
                held = true;
            }
            Err(e) => return Err(e),
        }
    }
    if held {
        return Ok(());
    }
    match remove_empty_dir(dir) {
        // Something landed between the listing and here: it stays, and so does
        // the folder.
        Err(e) if e.kind() == std::io::ErrorKind::DirectoryNotEmpty => Ok(()),
        result => result,
    }
}

/// Whether nothing but OS junk files the move left out is in `dir`, so that only the
/// folder itself is what stays.
fn holds_only_junk(dir: &Path, os_junk: OsJunkFiles) -> bool {
    cmdr_fs::dir_read::read_dir(dir).is_ok_and(|entries| {
        entries.into_iter().all(|entry| {
            entry.is_ok_and(|entry| {
                let is_directory = entry.file_type().is_ok_and(|kind| kind.is_dir());
                os_junk.leaves_out(&entry.file_name(), is_directory)
            })
        })
    })
}

/// Counts what the scan never saw under `dir`: what arrived while the move ran.
/// A whole unknown subtree counts once, since that's the item a person would
/// recognize in the pane. Anything the scan DID see isn't news — a Skip the user
/// asked for is not a surprise — so it isn't counted. Nor is the AppleDouble
/// sidecar of an item that stayed: the scan left it out on purpose, and it's
/// that item's xattrs (`cmdr_fs::apple_double`). Nor is anything in
/// `left_by_the_scan`, which the scan met and left where it is.
///
/// The scanned folders still to look in wait on a `Vec`, ❌ never a call per
/// level (#1541, `transfer/volume/DETAILS.md` § "The walk keeps its depth on
/// the heap"); a count adds up the same in any order. A folder that can't be
/// read counts nothing.
fn count_unscanned_entries(
    dir: &Path,
    scanned_paths: &HashSet<PathBuf>,
    left_by_the_scan: &HashSet<PathBuf>,
    sidecars: &SidecarRule,
    os_junk: OsJunkFiles,
) -> u32 {
    let mut count = 0;
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let (Ok(dir_meta), Ok(entries)) = (fs::symlink_metadata(&dir), cmdr_fs::dir_read::read_dir(&dir)) else {
            continue;
        };
        let device = device_of(&dir_meta);
        for entry in entries.flatten() {
            let path = entry.path();
            if left_by_the_scan.contains(&path) {
                continue;
            }
            if !scanned_paths.contains(&path) {
                let is_directory = entry.file_type().is_ok_and(|kind| kind.is_dir());
                if !sidecars.is_sidecar(&dir, device, &entry.file_name())
                    && !os_junk.leaves_out(&entry.file_name(), is_directory)
                {
                    count += 1;
                }
            } else if fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
                pending.push(path);
            }
        }
    }
    count
}

#[cfg(test)]
#[path = "source_sweep_deep_tree_tests.rs"]
mod deep_tree_tests;
