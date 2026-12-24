//! One type replacement, as one step: a folder where the plan copies a file, or the reverse,
//! whose old entry goes for good. ❗ However it ends, the old entry or its full replacement is
//! there under its name.
//!
//! 1. Whether the copies would land anything is asked again, since the run may have worked for hours
//!    since its start.
//! 2. The folders above it are still real ones (`run_landing_folder.rs`), and the old entry is
//!    looked at again, whole. Anything the review didn't name in it, that changed since, or that
//!    no path reaches, holds the replacement back, and nothing is touched.
//! 3. It goes aside, recorded in the in-flight ledger, so a crash from here on is the sweep's to
//!    settle (`in_flight_sweep.rs`).
//! 4. Its copies run, every batch of them.
//! 5. A complete replacement lets the reviewed files go, each checked once more with the folders
//!    above it, and the folders once they're empty: ❌ never the whole tree, ❌ never through a
//!    link a share calls a folder. What's left is kept beside it. Anything less than complete brings the old entry back to its name, and what had landed is kept beside it.
//!
//! `crates/cmdr-operations/DETAILS.md` § "Synchronize" has the decisions.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{EntryKind, RenameWork, Volume, VolumeError};
use cmdr_operation_log::types::SkipReason;

use super::super::super::carry::{Beside, Carried, carry, carry_back, holds_something, keep_beside};
use super::super::super::delete::{delete_checked_file, first_locked_path};
use super::super::super::in_flight_temps::ItemKind;
use super::super::super::state::WriteOperationState;
use super::super::super::target_binding::TargetExpectation;
use super::super::super::transfer::recovered_name::take_kept_originals;
use super::super::super::transfer::volume::{
    DisplacedDestination, PathRole, PathedVolumeError, WriteFailure, displace_destination_as, failed_path_text,
};
use super::super::super::transfer::volume_outage::through_outages;
use super::super::super::types::{
    KeptAsideReason, RecoveredOriginal, SourceItemOutcome, WriteOperationError, WriteOperationPhase,
    WriteOperationType, WriteProgressEvent,
};
use super::super::parts::PartKind;
use super::super::plan::Replacement;
use super::super::tally::Tally;
use super::{DeleteItem, Ending, Runner};

/// A replacement reports as the copy it is to the person, its removals included.
const PHASE: WriteOperationPhase = WriteOperationPhase::Copying;

/// Why something in a replacement stayed behind that isn't there for good: the review no longer
/// holds, so the replacement isn't the one the person agreed to. Every other reason (a broken
/// link, a name the drive can't store) is as full as the replacement can get there.
const NOT_AS_REVIEWED: [SkipReason; 3] = [
    SkipReason::Drift,
    SkipReason::TargetChanged,
    SkipReason::UnverifiablePrecondition,
];

/// What a look at the old entry found.
enum Look {
    /// It's what the person reviewed.
    AsReviewed {
        is_directory: bool,
    },
    /// Nothing is there any more.
    Gone,
    Differs(Differences),
}

/// Why the old entry isn't what the person reviewed.
// DEFAULT-OK: nothing found yet that says so.
#[derive(Default)]
struct Differences {
    /// The reason for each item that has one of its own.
    reasons: HashMap<AppPathBuf, SkipReason>,
    /// The items no path can be trusted to reach (`../out_of_reach.rs`).
    unreached: HashSet<AppPathBuf>,
}

/// The old entry, out of the way.
struct OldEntry {
    held: DisplacedDestination,
    is_directory: bool,
    /// How many files moved here one by one, on a store that renames no folder. `None` where it
    /// moved whole.
    in_pieces: Option<usize>,
}

/// How a try to set the old entry aside ended.
enum SetAside {
    Done(OldEntry),
    /// Nothing was there to set aside.
    Gone,
    /// It stays where it is, for this.
    HeldBack(SkipReason),
    Ended(Ending),
}

/// Whether the copies made a complete replacement.
enum Landed {
    Whole,
    /// Not complete, and why when a step says so.
    InPart(Option<SkipReason>),
}

impl Runner {
    /// Runs `unit`, and answers what ends the run, if anything does. `held` names the replacements
    /// that would land nothing, each with why.
    pub(super) async fn replace(
        &mut self,
        unit: &Replacement,
        held: &HashMap<AppPathBuf, SkipReason>,
    ) -> Option<Ending> {
        if let Some(why) = held.get(&unit.place) {
            return self.leave_old(unit, &Differences::default(), *why).await;
        }
        // Asked again, now that it's this one's turn: the run may have copied for hours since the
        // start, and a link may lead somewhere else by now, or its target be gone.
        match self.why_it_lands_nothing(unit.batches.iter(), &unit.place).await {
            Ok(None) => {}
            Ok(Some(why)) => return self.leave_old(unit, &Differences::default(), why).await,
            Err(ending) => return Some(ending),
        }
        // Behind a folder that became a link stands somebody else's entry, however alike it looks.
        if let Some(folder) = unit.place.parent() {
            let volume = Arc::clone(self.volume(unit.side));
            if let Err(why) = self.lands_in_its_folder(&*volume, unit.side, folder).await {
                return self.leave_old(unit, &Differences::default(), why).await;
            }
        }
        let is_directory = match self.look_again(unit).await {
            Ok(Look::AsReviewed { is_directory }) => Some(is_directory),
            Ok(Look::Gone) => None,
            Ok(Look::Differs(differences)) => {
                let why = match differences.unreached.is_empty() {
                    true => SkipReason::TargetChanged,
                    false => SkipReason::UnverifiablePrecondition,
                };
                return self.leave_old(unit, &differences, why).await;
            }
            Err(ending) => return Some(ending),
        };
        // The record names the volume it's on, which a run's own state has two of.
        let state = Arc::new(WriteOperationState::child_of(&self.state).with_journal_volumes(
            self.volume_id(unit.side.other()).into(),
            self.volume_id(unit.side).into(),
        ));
        let old = match is_directory {
            None => None,
            Some(is_directory) => match self.set_old_aside(unit, &state, is_directory).await {
                SetAside::Done(old) => Some(old),
                SetAside::Gone => None,
                SetAside::HeldBack(why) => {
                    self.kept_aside.extend(take_kept_originals(&state));
                    return self.leave_old(unit, &Differences::default(), why).await;
                }
                SetAside::Ended(ending) => {
                    self.kept_aside.extend(take_kept_originals(&state));
                    return Some(ending);
                }
            },
        };

        let cleared = self.cleared(unit).await;
        let outer = std::mem::take(&mut self.tally);
        self.withheld = Some(Vec::new());
        let mut ended = None;
        for batch in &unit.batches {
            if self.state.stop_or_park_async().await {
                ended = Some(Ending::Cancelled);
                break;
            }
            ended = self.copy(batch, &cleared, held).await;
            if ended.is_some() {
                break;
            }
        }
        let landed = self.landed(unit, ended.as_ref()).await;
        let copies = std::mem::replace(&mut self.tally, outer);

        let ended = match (landed, old) {
            (Landed::Whole, old) => {
                self.settle_copies(copies, None);
                ended.or(self.let_old_go(unit, old).await)
            }
            // Nothing was out of the way, so nothing comes back.
            (Landed::InPart(_), None) => {
                self.settle_copies(copies, None);
                if ended.is_none() {
                    self.settle_gone(unit);
                }
                ended
            }
            (Landed::InPart(why), Some(old)) => {
                self.bring_old_back(unit, old, !cleared.is_empty(), copies.done).await;
                self.settle_copies(copies, Some((why, ended.is_some())));
                if ended.is_none() {
                    for item in &unit.deletes {
                        self.settle_unrun(&item.path, SourceItemOutcome::Skipped, false, why, item.size, PHASE);
                    }
                }
                ended
            }
        };
        self.kept_aside.extend(take_kept_originals(&state));
        ended
    }

    /// Leaves the old entry as it is: every removal is skipped, for its own reason or `why`, and
    /// so is every copy, held back by the place it would land in.
    async fn leave_old(&mut self, unit: &Replacement, differences: &Differences, why: SkipReason) -> Option<Ending> {
        for item in &unit.deletes {
            if differences.unreached.contains(&item.path) {
                self.leave_unreached(&item.path, item.size, PHASE);
                continue;
            }
            let reason = differences.reasons.get(&item.path).copied().unwrap_or(why);
            self.settle_unrun(
                &item.path,
                SourceItemOutcome::Skipped,
                false,
                Some(reason),
                item.size,
                PHASE,
            );
        }
        let held = HashMap::from([(unit.place.clone(), why)]);
        for batch in &unit.batches {
            if let Some(ending) = self.copy(batch, &HashSet::new(), &held).await {
                return Some(ending);
            }
        }
        None
    }

    /// Whether the old entry holds what the person reviewed and nothing else, by listing it whole.
    /// `Err` ends the run: a cancel, or a side that's out. Nothing was touched.
    async fn look_again(&self, unit: &Replacement) -> Result<Look, Ending> {
        let volume = Arc::clone(self.volume(unit.side));
        let root = match TargetExpectation::read(&*volume, &unit.place).await {
            Ok(TargetExpectation::Absent) => return Ok(Look::Gone),
            Ok(root) => root,
            Err(_) => return Ok(differs(&unit.place, SkipReason::UnverifiablePrecondition)),
        };
        let is_directory = root == TargetExpectation::Directory;
        // A lookup of one of these may open the file beside it, so nothing here may go by its path.
        let mut unreached: HashSet<AppPathBuf> = (unit.deletes.iter())
            .filter(|item| item.shares_its_name)
            .map(|item| item.path.clone())
            .collect();
        let mut found = HashMap::from([(unit.place.clone(), root)]);
        let mut waiting = if is_directory {
            vec![unit.place.clone()]
        } else {
            Vec::new()
        };
        while let Some(folder) = waiting.pop() {
            if self.state.stop_or_park_async().await {
                return Err(Ending::Cancelled);
            }
            let listed = through_outages(&self.state, &[&volume], || async {
                let listed = list_a_real_folder(&*volume, &folder).await;
                listed.map_err(|e| PathedVolumeError::new(PathRole::Destination, &folder, e))
            })
            .await;
            let entries = match listed {
                Ok(Some(entries)) => entries,
                // What it leads to was never this entry's to replace, whatever the review listed.
                Ok(None) => return Ok(differs(&folder, SkipReason::TargetChanged)),
                Err(failure) if failure.error.transport_fault().is_some() => return Err(ended_by(failure)),
                Err(failure) if matches!(failure.error, VolumeError::Cancelled(_)) => return Err(Ending::Cancelled),
                Err(_) => return Ok(differs(&folder, SkipReason::UnverifiablePrecondition)),
            };
            for entry in entries {
                let live = TargetExpectation::of_entry(&entry);
                let path = entry.path.as_app_path().to_owned();
                if live == TargetExpectation::Directory {
                    waiting.push(path.clone());
                }
                if found.contains_key(&path) || is_out_of_reach(&*volume, &path).await {
                    unreached.insert(path.clone());
                }
                found.insert(path, live);
            }
        }
        if !unreached.is_empty() {
            return Ok(Look::Differs(Differences {
                unreached,
                ..Differences::default()
            }));
        }
        let entries = found.len();
        let mut reasons = HashMap::new();
        let mut reviewed = 0;
        for item in &unit.deletes {
            // A listing may spell a name its own way, so one it doesn't name is asked about.
            let live = match found.remove(&item.path) {
                Some(live) => live,
                None => match TargetExpectation::read(&*volume, &item.path).await {
                    Ok(live) => live,
                    Err(_) => {
                        reasons.insert(item.path.clone(), SkipReason::UnverifiablePrecondition);
                        continue;
                    }
                },
            };
            if live == TargetExpectation::Absent {
                continue;
            }
            reviewed += 1;
            if !item.target.is_met_by(&live) {
                reasons.insert(item.path.clone(), SkipReason::TargetChanged);
            }
        }
        // More in there than the person reviewed: the folders holding it say so.
        if reviewed < entries {
            for unknown in found.keys() {
                if let Some(folder) = unknown.parent() {
                    reasons.entry(folder.to_owned()).or_insert(SkipReason::DirNotEmpty);
                }
            }
        }
        if !reasons.is_empty() || reviewed < entries {
            return Ok(Look::Differs(Differences {
                reasons,
                ..Differences::default()
            }));
        }
        // A lock the delete would go straight through on Windows stops the run here, as it stops
        // a plain delete there.
        let files = unit.deletes.iter().filter(|d| !d.is_folder()).map(|d| d.path.clone());
        if let Some(locked) = first_locked_path(&volume, &self.state, files).await {
            return Err(Ending::Failed(WriteOperationError::FileLocked {
                path: failed_path_text(&locked),
            }));
        }
        Ok(Look::AsReviewed { is_directory })
    }

    /// Sets the old entry aside, recorded before it moves. What stops it leaves the entry under
    /// its name, or, on a side that's out, recorded for the side's return.
    async fn set_old_aside(
        &self,
        unit: &Replacement,
        state: &Arc<WriteOperationState>,
        is_directory: bool,
    ) -> SetAside {
        let volume = self.volume(unit.side);
        // What a sweep does with it depends on what may be at its name by then: a folder lands
        // over several copies, and a file whole or not at all.
        let kind = |destination: AppPathBuf| match is_directory {
            true => ItemKind::VolumeAside { destination },
            false => ItemKind::HeldForFolder {
                destination,
                expected_size: unit
                    .batches
                    .iter()
                    .flat_map(|batch| &batch.items)
                    .map(|item| item.size)
                    .sum(),
            },
        };
        let work = through_outages(state, &[volume], || async {
            let work = volume.rename_work(&unit.place).await;
            work.map_err(|e| PathedVolumeError::new(PathRole::Destination, &unit.place, e))
        })
        .await;
        let failure = match work {
            Ok(RenameWork::OneCall) => {
                match displace_destination_as(state, volume, &unit.place, is_directory, kind).await {
                    Ok(Some(held)) => {
                        return SetAside::Done(OldEntry {
                            held,
                            is_directory,
                            in_pieces: None,
                        });
                    }
                    Ok(None) => return SetAside::Gone,
                    Err(failure) => failure,
                }
            }
            Ok(RenameWork::CopyThenDelete) => {
                let held =
                    DisplacedDestination::recorded(state, volume, &unit.place, is_directory, kind(unit.place.clone()))
                        .await;
                let frame = self.rebase.lock_ignore_poison().frame(&self.id, PHASE);
                let along = GoingAside {
                    state,
                    reviewed: unit.deletes.iter().map(|item| (&*item.path, &item.target)).collect(),
                    shown: Shown::going_aside(&self.state, &self.events, frame),
                };
                let carried = carry(&**volume, &unit.place, held.aside_app(), &along).await;
                let old = OldEntry {
                    held,
                    is_directory,
                    in_pieces: Some(along.shown.moved_so_far()),
                };
                match carried {
                    Ok(Carried::Whole) => return SetAside::Done(old),
                    // Something in it turned up or changed meanwhile, so it isn't what was reviewed.
                    Ok(Carried::InPart) => {
                        let shown = self.coming_back(volume, along.shown.moved_so_far());
                        self.gather(unit, old, volume, &shown).await;
                        return SetAside::HeldBack(SkipReason::TargetChanged);
                    }
                    Err(error) => {
                        let shown = self.coming_back(volume, along.shown.moved_so_far());
                        self.gather(unit, old, volume, &shown).await;
                        PathedVolumeError::new(PathRole::Destination, &unit.place, error)
                    }
                }
            }
            Err(failure) => failure,
        };
        match failure.error {
            // A drive that can't move it out of the way can't replace it safely.
            VolumeError::NotSupported => SetAside::HeldBack(SkipReason::UnverifiablePrecondition),
            _ => SetAside::Ended(ended_by(failure)),
        }
    }

    /// The place `unit` replaces, as the copies ask for it: named once it's empty.
    async fn cleared(&self, unit: &Replacement) -> HashSet<AppPathBuf> {
        let volume = self.volume(unit.side);
        match TargetExpectation::read(&**volume, &unit.place).await {
            Ok(TargetExpectation::Absent) => HashSet::from([unit.place.clone()]),
            _ => HashSet::new(),
        }
    }

    /// Whether the copies that just ran are a complete replacement: every one of them settled,
    /// none left out because the review no longer holds, and something is at the name. ❗ A run a
    /// failure ended never is: what it says about the disk goes for what landed too.
    async fn landed(&self, unit: &Replacement, ended: Option<&Ending>) -> Landed {
        if matches!(ended, Some(Ending::Failed(_) | Ending::Completed)) {
            return Landed::InPart(None);
        }
        let verdicts = self.withheld.as_deref().unwrap_or_default();
        let short = verdicts
            .iter()
            .find_map(|verdict| match (verdict.outcome, verdict.skip_reason) {
                (SourceItemOutcome::Failed, _) => Some(None),
                (SourceItemOutcome::Skipped, Some(why)) if NOT_AS_REVIEWED.contains(&why) => Some(Some(why)),
                _ => None,
            });
        if let Some(why) = short {
            return Landed::InPart(why);
        }
        if let Some(why) = self.tally.left_out_for(&NOT_AS_REVIEWED) {
            return Landed::InPart(Some(why));
        }
        let steps: usize = unit.batches.iter().map(|batch| batch.items.len()).sum();
        if verdicts.len() < steps {
            return Landed::InPart(None);
        }
        let volume = self.volume(unit.side);
        // A stat that follows links finds nothing at a link that landed broken, as itself.
        match volume.entry_kind(&unit.place).await {
            Ok(_) => Landed::Whole,
            Err(_) => Landed::InPart(verdicts.iter().find_map(|verdict| verdict.skip_reason)),
        }
    }

    /// Reports the copies' withheld verdicts and counts them with the run's. `undone` says the old
    /// entry came back, for this reason, and whether the run ended there: what had landed then
    /// reads as skipped, or, in a run that ended, as never reached.
    fn settle_copies(&mut self, copies: Tally, undone: Option<(Option<SkipReason>, bool)>) {
        let verdicts = self.withheld.take().unwrap_or_default();
        for mut verdict in verdicts {
            if let (Some((why, ended)), SourceItemOutcome::Done) = (undone, verdict.outcome) {
                if ended {
                    continue;
                }
                verdict.outcome = SourceItemOutcome::Skipped;
                verdict.skip_reason = why;
            }
            self.events.emit_source_item_done(verdict);
        }
        self.tally.add(match undone {
            Some((why, _)) => copies.undone(why),
            None => copies,
        });
        self.tick(PHASE);
    }

    /// Every removal of an entry that was gone already: what they wanted holds.
    fn settle_gone(&mut self, unit: &Replacement) {
        for item in &unit.deletes {
            self.settle_unrun(&item.path, SourceItemOutcome::Done, true, None, item.size, PHASE);
        }
    }

    /// The replacement is complete: the old entry's reviewed files go, each checked again where it
    /// is now, then its folders, each only once it's empty. What stays is kept beside the
    /// replacement: something that turned up in it, a file that won't go, or all that was left
    /// when the person stopped the run.
    async fn let_old_go(&mut self, unit: &Replacement, old: Option<OldEntry>) -> Option<Ending> {
        let Some(mut old) = old else {
            self.settle_gone(unit);
            return None;
        };
        // ❗ Before anything goes: from here on a sweep must leave the replacement where it is.
        if !old.is_directory {
            let destination = unit.place.clone();
            old.held.record_as(ItemKind::VolumeAside { destination }).await;
        }
        // ❗ The way settled as it was set aside: a mount would go into a link it calls a folder.
        let volume = old.held.way_out(self.volume(unit.side));
        let aside_names = old.held.aside_app().names().count();
        let mut ended = None;
        // The entry itself went, so nothing of it is left.
        let mut gone = false;
        for item in &unit.deletes {
            if self.state.stop_or_park_async().await {
                ended = Some(Ending::Cancelled);
                break;
            }
            let Some(at) = item.path.rebase(&unit.place, old.held.aside_app()) else {
                continue;
            };
            // Below a link stands somebody else's entry, however alike it looks. A folder has to be
            // one itself too.
            let inside = at.names().count().saturating_sub(aside_names);
            let (folder, folders) = match item.is_folder() {
                true => (Some(&*at), inside + 1),
                false => (at.parent(), inside),
            };
            let behind_a_link = self.real_folders.link_among(&*volume, unit.side, folder, folders);
            if let Some(why) = behind_a_link.await {
                self.keep_old(item, why);
                continue;
            }
            let removed = if item.is_folder() {
                self.remove_old_folder(&volume, item, &at).await
            } else {
                match self.remove_old_file(&volume, item, &at).await {
                    Ok(removed) => removed,
                    Err(ending) => {
                        ended = Some(ending);
                        break;
                    }
                }
            };
            gone |= removed && item.path == unit.place;
        }
        // Gone for sure, or it's kept: a side that can't say keeps the record.
        if gone
            || matches!(
                volume.entry_kind(old.held.aside_app()).await,
                Err(VolumeError::NotFound(_))
            )
        {
            old.held.forget();
            return ended;
        }
        let frame = self.rebase.lock_ignore_poison().frame(&self.id, PHASE);
        let shown = Shown::going_aside(&self.state, &self.events, frame);
        let kept = keep_beside(&*volume, old.held.aside_app(), &unit.place, Beside::Recovered, &shown).await;
        let kept_at = kept.clone().unwrap_or_else(|| old.held.aside_app().to_owned());
        self.kept_aside.push(RecoveredOriginal::at(
            &unit.place,
            &kept_at,
            KeptAsideReason::LeftOfReplaced,
        ));
        match kept {
            Some(_) => old.held.forget(),
            None => old.held.keep_record_for_arrival(),
        }
        ended
    }

    /// One reviewed file of the old entry, at `at` now. It goes only while it's still what the
    /// person reviewed. Answers whether it's gone; `Err` ends the run.
    async fn remove_old_file(
        &mut self,
        volume: &Arc<dyn Volume>,
        item: &DeleteItem,
        at: &AppPath,
    ) -> Result<bool, Ending> {
        let entry = match volume.get_metadata(at).await {
            Ok(entry) => entry,
            Err(VolumeError::NotFound(_)) => {
                self.settle_unrun(&item.path, SourceItemOutcome::Done, true, None, item.size, PHASE);
                return Ok(true);
            }
            Err(_) => {
                self.keep_old(item, SkipReason::UnverifiablePrecondition);
                return Ok(false);
            }
        };
        if !still_reviewed(&**volume, &item.target, &TargetExpectation::of_entry(&entry)) {
            self.keep_old(item, SkipReason::TargetChanged);
            return Ok(false);
        }
        let kind = PartKind::Delete(item.side);
        let part = self.open_part(kind, None);
        let volume_id = self.volume_id(item.side).to_string();
        match delete_checked_file(volume, &volume_id, &part, at, &item.path, &entry).await {
            Ok(()) => {
                self.parts.note_done(kind, 1);
                self.settle_unrun(&item.path, SourceItemOutcome::Done, true, None, item.size, PHASE);
                Ok(true)
            }
            Err(WriteOperationError::Cancelled { .. }) => Err(Ending::Cancelled),
            Err(error) => {
                self.settle_unrun(&item.path, SourceItemOutcome::Failed, false, None, item.size, PHASE);
                Err(Ending::Failed(error))
            }
        }
    }

    /// One folder of the old entry, at `at` now, which goes only once it's empty. Answers whether
    /// it's gone.
    async fn remove_old_folder(&mut self, volume: &Arc<dyn Volume>, item: &DeleteItem, at: &AppPath) -> bool {
        match volume.delete_directory(at, None).await {
            Ok(()) | Err(VolumeError::NotFound(_)) => {
                self.settle_unrun(&item.path, SourceItemOutcome::Done, true, None, item.size, PHASE);
                return true;
            }
            Err(error) if holds_something(&**volume, at, &error).await => {
                self.keep_old(item, SkipReason::DirNotEmpty);
            }
            Err(error) => {
                log::warn!(
                    target: "sync",
                    "sync {}: an empty folder of a replaced entry wouldn't go: {}",
                    self.id,
                    cmdr_fs::log_error::LogError(&error)
                );
                self.settle_unrun(&item.path, SourceItemOutcome::Failed, false, None, item.size, PHASE);
            }
        }
        false
    }

    fn keep_old(&mut self, item: &DeleteItem, why: SkipReason) {
        self.settle_unrun(
            &item.path,
            SourceItemOutcome::Skipped,
            false,
            Some(why),
            item.size,
            PHASE,
        );
    }

    /// Brings the old entry back to its name. `ours` says the copies ran, so a folder at the name is
    /// the part of it they landed, and it moves beside the old entry, ❌ never removed (a cancel
    /// keeps what it copied). A file there never moves: one of ours lands whole or not at all, so
    /// it's the full replacement, or somebody else's. Then, and when the folder won't move, the old
    /// entry is what's kept beside its name. `landed` steps did land, which a store that moves file
    /// by file counts as it goes.
    async fn bring_old_back(&mut self, unit: &Replacement, old: OldEntry, ours: bool, landed: usize) {
        let volume = Arc::clone(self.volume(unit.side));
        let shown = self.coming_back(&volume, landed + old.in_pieces.unwrap_or(0));
        let mut unfinished = None;
        if ours && let Ok(EntryKind::Directory) = volume.entry_kind(&unit.place).await {
            // An empty folder holds nothing worth keeping. ❗ This refuses one that holds anything.
            let empty = volume.delete_directory(&unit.place, None).await.is_ok();
            if !empty {
                unfinished = keep_beside(&*volume, &unit.place, &unit.place, Beside::Unfinished, &shown).await;
            }
        }
        // Files that move one by one would go in among whatever holds the name.
        let back = if old.in_pieces.is_some() {
            match volume.entry_kind(&unit.place).await {
                Err(VolumeError::NotFound(_)) => self.gather(unit, old, &volume, &shown).await,
                _ => {
                    self.keep_old_beside(unit, old, &volume, &shown).await;
                    false
                }
            }
        } else {
            match old.held.restore(&volume).await {
                None => true,
                Some(mut kept) => {
                    if kept.reason == KeptAsideReason::FolderTookName {
                        kept.reason = KeptAsideReason::NameTaken;
                    }
                    self.kept_aside.push(kept.of(&unit.place));
                    false
                }
            }
        };
        if let (true, Some(at)) = (back, unfinished) {
            let reason = KeptAsideReason::ReplacementUnfinished;
            self.kept_aside.push(RecoveredOriginal::at(&unit.place, &at, reason));
        }
    }

    /// Shows `files` files on their way back one by one, or nothing on a volume where a whole folder
    /// moves in one call.
    fn coming_back(&self, volume: &Arc<dyn Volume>, files: usize) -> Option<Shown> {
        if !volume.renames_can_copy() || files == 0 {
            return None;
        }
        let (id, phase) = (self.id.clone(), WriteOperationPhase::RollingBack);
        let frame = WriteProgressEvent::new(id, WriteOperationType::Sync, phase, None, 0, files, 0, 0);
        Some(Shown::coming_back(&self.state, &self.events, frame))
    }

    /// Keeps the old entry as ` (recovered)`, its name being taken. What stays under its scratch name
    /// is recorded, for a sweep to try again.
    async fn keep_old_beside(
        &mut self,
        unit: &Replacement,
        old: OldEntry,
        volume: &Arc<dyn Volume>,
        shown: &Option<Shown>,
    ) {
        let Some(kept) = keep_beside(&**volume, old.held.aside_app(), &unit.place, Beside::Recovered, shown).await
        else {
            old.held.keep_for_arrival();
            return;
        };
        let reason = KeptAsideReason::NameTaken;
        self.kept_aside.push(RecoveredOriginal::at(&unit.place, &kept, reason));
        old.held.forget();
    }

    /// Brings an entry that moves file by file back together at its name, and says whether all of
    /// it is there. What isn't stays recorded, for a sweep to try again.
    async fn gather(&self, unit: &Replacement, old: OldEntry, volume: &Arc<dyn Volume>, shown: &Option<Shown>) -> bool {
        match carry_back(&**volume, old.held.aside_app(), &unit.place, shown).await {
            // Nothing had moved yet.
            Ok(Carried::Whole) | Err(VolumeError::NotFound(_)) => {
                old.held.forget();
                true
            }
            other => {
                log::warn!(
                    target: "sync",
                    "sync {}: a replaced entry isn't all back under its name yet: {:?}",
                    self.id,
                    other.map_err(|error| cmdr_fs::log_error::LogError(&error).to_string())
                );
                old.held.keep_for_arrival();
                false
            }
        }
    }
}

/// Whether the file set aside is still the one that was reviewed. Its size and date went along
/// with a rename. A store that copies to rename may have given the copy a new date, and the entry
/// was held to its own right before it moved, so there the size answers.
fn still_reviewed(volume: &dyn Volume, reviewed: &TargetExpectation, live: &TargetExpectation) -> bool {
    match (reviewed, live) {
        (TargetExpectation::File { size, .. }, TargetExpectation::File { size: now, .. })
            if volume.renames_can_copy() =>
        {
            size.is_none() || size == now
        }
        _ => reviewed.is_met_by(live),
    }
}

/// What `folder` holds, or `None` when it's a link that `volume`'s listings call a folder
/// (`crate::share_links`): asked right before the listing, which would go through it.
async fn list_a_real_folder(volume: &dyn Volume, folder: &AppPath) -> Result<Option<Vec<FileEntry>>, VolumeError> {
    if !volume.backend_kind().listings_mark_links() && volume.entry_kind(folder).await? != EntryKind::Directory {
        return Ok(None);
    }
    volume.list_directory(folder, None).await.map(Some)
}

fn differs(at: &AppPath, why: SkipReason) -> Look {
    Look::Differs(Differences {
        reasons: HashMap::from([(at.to_owned(), why)]),
        ..Differences::default()
    })
}

/// Whether the item its folder just listed at `path` is one a lookup of that path doesn't find: a
/// mounted share that shows a server's name in another form than it takes (`../twin_names.rs`).
/// Costs nothing for an ASCII name, or for a volume that finds names by their own bytes.
async fn is_out_of_reach(volume: &dyn Volume, path: &AppPath) -> bool {
    volume.local_path().is_some()
        && path.file_name().is_some_and(|name| !name.wire().is_ascii())
        && matches!(
            TargetExpectation::read(volume, path).await,
            Ok(TargetExpectation::Absent)
        )
}

fn ended_by(failure: PathedVolumeError) -> Ending {
    match WriteFailure::from(failure).error {
        WriteOperationError::Cancelled { .. } => Ending::Cancelled,
        error => Ending::Failed(error),
    }
}

#[path = "run_replacement_moves.rs"]
mod moves;
use moves::{GoingAside, Shown};
