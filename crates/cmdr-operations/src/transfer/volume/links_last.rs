//! The links of a stranger's archive, made once everything else of the copy is in place
//! (`Volume::links_land_last`). `DETAILS.md` § "An archive's links land last" holds the
//! rules this file keeps, by number.
//!
//! The walk notes each link it meets in its source's `CreatedPaths` ([`WaitingLink`]) and
//! goes on; a source with one is [`HeldSource`], neither reported nor dated yet. When the
//! serial driver has gone through every source, [`LinkPass`] lands them one at a time.
//!
//! ❗ Nothing here writes a byte, sets a date or a mark on a link, or removes a folder, and
//! a link never takes a folder's name. Those are what keep a crafted archive inside the
//! folder it's extracted to, ❌ never a check of where a target points: it's made as it is.

use super::super::super::endings::{LeftOut, NotLanded};
use cmdr_operation_log::types::OperationId;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{EntryKind, Volume, VolumeError, VolumeId};
use cmdr_operation_log::types::SkipReason;

use super::super::super::conflict::ApplyToAll;
use super::super::super::event_sinks::OperationEventSink;
use super::super::super::journal;
use super::super::super::ledger::WrittenFile;
use super::super::super::state::WriteOperationState;
use super::super::super::types::{DestinationEntry, SkipCause, VolumeCopyConfig};
use super::super::transfer_driver::{
    LeafProgressLedger, PreSkips, SourceLeaves, SourceProgress, SourceVerdict, emit_source_outcome,
};
use super::super::transfer_probe::{DriverPhase, OperationProbe};
use super::super::volume_outage::{self, through_outages};
use super::conflict::{ClashOutcome, ResolvedConflict, resolve_volume_conflict};
use super::displaced_destination::DisplacedLedger;
use super::failed_item::{Ends, Failed};
use super::folder_metadata::FolderMetadata;
use super::landing::{DestFolder, NewName, destination_refuses, landing_at};
use super::link_carry::{LinkCarry, ListedLink, not_held};
use super::listed_name::{TopLevel, top_level};
use super::merge_ctx::{CreatedPaths, FileWindow, MergeCtx, WaitingLink};
use super::naming::take_back_reservation;
use super::preflight::SourceHint;
use super::refused_item::{RefusalSubject, name_refused_at, no_content_reason, skip_if_refused};
use super::strategy::{LandingName, Replaces, staging_for};
use super::stream_pipe::land_link;
use super::transfer_error::{AtPath, PathedVolumeError, WriteFailure, failed_path_text};

/// A top-level source whose files are in, waiting for its links.
pub(super) struct HeldSource {
    source: AppPathBuf,
    /// Where its root landed, which its journal rows are rebased from.
    landed_at: AppPathBuf,
    /// Its ledger. What's in it by now is recorded; what the pass adds is links.
    created: CreatedPaths,
    progress: Arc<SourceProgress>,
    kind: HeldKind,
}

/// What a [`HeldSource`] was selected as, which decides how its skips count.
enum HeldKind {
    /// A folder with links in it: a skip is one item inside it.
    Folder,
    /// The link itself, so a skip is the whole source.
    Link { leaves: SourceLeaves },
}

impl HeldSource {
    /// A folder whose walk noted links ([`CreatedPaths::has_waiting_links`]).
    pub(super) fn folder(
        source: AppPathBuf,
        landed_at: AppPathBuf,
        created: CreatedPaths,
        progress: Arc<SourceProgress>,
    ) -> Self {
        Self {
            source,
            landed_at,
            created,
            progress,
            kind: HeldKind::Folder,
        }
    }
}

/// `sources` without the links among them that land last, and those links. `passed_by`
/// are the sources the driver skips up front, which stay its own.
pub(super) async fn set_selected_links_aside(
    source_volume: &Arc<dyn Volume>,
    sources: &[AppPathBuf],
    passed_by: &PreSkips,
) -> (Vec<AppPathBuf>, Vec<AppPathBuf>) {
    if !source_volume.links_land_last() {
        return (sources.to_vec(), Vec::new());
    }
    let are_links: HashSet<AppPathBuf> = source_volume.links_among(sources).await.into_iter().collect();
    sources
        .iter()
        .cloned()
        .partition(|source| passed_by.get(source).is_some() || !are_links.contains(source))
}

/// What the pass reads, and the operation's ledgers it adds to.
pub(super) struct LinkPass<'a> {
    pub(super) events: &'a dyn OperationEventSink,
    pub(super) operation_id: &'a OperationId,
    pub(super) state: &'a Arc<WriteOperationState>,
    pub(super) source_volume: &'a Arc<dyn Volume>,
    pub(super) dest_volume: &'a Arc<dyn Volume>,
    /// The folder the copy goes into, which the person picked: every folder BELOW it has
    /// to be a real one.
    pub(super) dest_root: &'a AppPath,
    pub(super) config: &'a VolumeCopyConfig,
    pub(super) apply_to_all: &'a Mutex<ApplyToAll>,
    pub(super) links: &'a LinkCarry,
    pub(super) journal_volumes: &'a Option<(VolumeId, VolumeId)>,
    pub(super) leaf_ledger: &'a Arc<LeafProgressLedger>,
    pub(super) displaced: &'a DisplacedLedger,
    pub(super) copied_paths: &'a Mutex<Vec<WrittenFile<AppPathBuf>>>,
    pub(super) op_probe: Option<&'a Arc<OperationProbe>>,
}

/// What the pass came to, for the driver's own counts.
// DEFAULT-OK: a pass that hasn't landed or skipped anything yet.
#[derive(Default)]
pub(super) struct LinkPassOutcome {
    /// What the landed links credited the byte bar, and the selected ones skipped.
    pub(super) bytes_done: u64,
    /// The failure that ended it.
    pub(super) error: Option<WriteFailure>,
    /// A stop, or a failure before the pass, kept links from being made.
    pub(super) left_links: bool,
}

/// How one link ended.
enum Landed {
    Link,
    Skipped(LeftOut),
}

impl LinkPass<'_> {
    /// Holds each selected link of `sources`, which the driver never saw.
    pub(super) fn hold_selected(
        &self,
        sources: Vec<AppPathBuf>,
        hints: &HashMap<AppPathBuf, SourceHint>,
    ) -> Vec<HeldSource> {
        let last_emit = Arc::new(Mutex::new(crate::rt::now()));
        sources
            .into_iter()
            .map(|source| {
                let chosen = self
                    .config
                    .leaves
                    .chosen_name_at(&source)
                    .or_else(|| self.state.target_names.chosen_for(&source));
                let (dest, name_refused) = match top_level(self.dest_root, &source, chosen) {
                    TopLevel::At(path) => (path, false),
                    TopLevel::Refused(shown) => (shown, true),
                };
                let progress = self.leaf_ledger.for_source(&source, Arc::clone(&last_emit));
                let leaves = SourceHint::leaves_of(hints.get(&source).copied());
                let created = CreatedPaths::default();
                created.wait_with(WaitingLink {
                    source: source.clone(),
                    dest: dest.clone(),
                    listed_size: leaves.bytes,
                    node: progress.node(),
                    name_refused,
                });
                HeldSource {
                    source,
                    landed_at: dest,
                    created,
                    progress,
                    kind: HeldKind::Link { leaves },
                }
            })
            .collect()
    }

    /// Makes the links of every held source, in order, then dates and reports each source.
    ///
    /// `went_through_all` is the driver's word that every other source is through: after a
    /// stop or a failure no link is made (rule 1 needs everything else done), and what the
    /// folders' files came to is all that's recorded.
    pub(super) async fn run(self, held: Vec<HeldSource>, went_through_all: bool) -> LinkPassOutcome {
        let mut outcome = LinkPassOutcome::default();
        let mut going = went_through_all;
        for source in held {
            let waiting = source.created.take_waiting_links();
            for link in waiting {
                if !going || self.state.stop_or_park_async().await {
                    (going, outcome.left_links) = (false, true);
                    break;
                }
                match self.land_or_leave_out(&link, &source.created).await {
                    Ok(Landed::Link) => {
                        let leaf = source.progress.begin_leaf(link.node);
                        leaf.complete(link.listed_size);
                        outcome.bytes_done += link.listed_size;
                    }
                    Ok(Landed::Skipped(why)) => {
                        let why = NotLanded::LeftOut(why);
                        source.created.record_skip(link.source.clone(), why);
                        // A selected one is its source whole: `settle` counts it.
                        if matches!(source.kind, HeldKind::Folder) {
                            source.progress.skip_leaf(link.listed_size, link.node, why);
                        }
                    }
                    Err(failure) => {
                        // A cancel decided nothing about the source, so it gets no verdict.
                        if !matches!(failure.error, VolumeError::Cancelled(_)) {
                            self.report(&source.source, SourceVerdict::Failed);
                            outcome.error = Some(WriteFailure::from(failure));
                        }
                        (going, outcome.left_links) = (false, true);
                        break;
                    }
                }
            }
            self.settle(source, going, &mut outcome).await;
        }
        outcome
    }

    /// [`Self::land`], whose failure is one link's when the copy carries on past it.
    async fn land_or_leave_out(&self, link: &WaitingLink, created: &CreatedPaths) -> Result<Landed, PathedVolumeError> {
        match self.land(link, created).await {
            Err(failure) if self.leaves_out(link, false, &failure).await => Ok(Landed::Skipped(LeftOut::Failed)),
            landed => landed,
        }
    }

    /// Whether the copy goes on without `link` (`failed_item.rs`).
    async fn leaves_out(&self, link: &WaitingLink, replaces: bool, failure: &PathedVolumeError) -> bool {
        let ends = Ends {
            state: self.state,
            source: self.source_volume,
            destination: self.dest_volume,
        };
        let failed = Failed {
            source: &link.source,
            dest: &link.dest,
            is_folder: false,
            files: 1,
            is_uncounted: false,
            replaces,
        };
        ends.leaves_out(failed, failure).await
    }

    /// Lands one link, or says why it's left out. `Err` ends the copy.
    async fn land(&self, link: &WaitingLink, created: &CreatedPaths) -> Result<Landed, PathedVolumeError> {
        if let Some(probe) = self.op_probe {
            probe.set_driver_phase_at(DriverPhase::TransferringSource, None, &link.source);
        }
        // Its target first, so a link nobody can make never sets anything aside or asks
        // about a clash.
        let target = match self.target(link).await {
            Ok(target) => target,
            Err(error) => {
                return match no_content_reason(&error) {
                    Some(reason) => Ok(self.nothing_to_land(link, reason)),
                    None => Err(error),
                };
            }
        };
        if link.name_refused || destination_refuses(self.state, &link.dest) {
            return self.refused(link, name_refused_at(&link.dest)).await;
        }
        // Rule 4: its folder is still the one the walk made or found.
        if let Some(folder) = link.dest.parent()
            && !self.is_a_real_folder(folder).await?
        {
            return Ok(self.name_taken(link, DestinationEntry::Link));
        }
        let (dest, hit) = through_outages(self.state, &[self.dest_volume], || async {
            landing_at(self.dest_volume, &link.dest, DestFolder::Unlisted, NewName::Respell)
                .await
                .at_destination(&*link.dest)
        })
        .await?
        .into_parts();

        let mut landing = LandingName::free(false);
        let (mut write_dest, mut replaces, mut reserved) = (dest.clone(), Replaces::Nothing, false);
        if let Some(hit) = hit {
            // Rule 2: a folder keeps its name, whatever the policy says, and nobody is asked.
            // Asked of the volume, since a row may call a link the folder it leads to.
            if self.kind_at(&dest).await? == Some(EntryKind::Directory) {
                return Ok(self.name_taken(link, DestinationEntry::Folder));
            }
            let resolved = resolve_volume_conflict(
                self.source_volume,
                &link.source,
                self.dest_volume,
                &dest,
                self.config,
                self.events,
                self.operation_id,
                self.state,
                self.apply_to_all,
                Some(link.listed_size),
                hit.size,
                Some(false),
                Some(&target),
            )
            .await?;
            let ResolvedConflict {
                write_path,
                reserved_placeholder,
                replaces: with,
                displaced,
            } = match resolved {
                ClashOutcome::Land(resolved) => resolved,
                ClashOutcome::Leave(why) => return Ok(Landed::Skipped(why)),
            };
            // Something became a folder while a person answered: the resolver set it aside
            // for them, and it goes straight back.
            if let Some(displaced) = displaced {
                self.displaced.hold(displaced);
                return Err(VolumeError::AlreadyExists(failed_path_text(&dest))).at_destination(&*dest);
            }
            // They may have taken a while: the folder is asked again too.
            if let Some(folder) = write_path.parent()
                && !self.is_a_real_folder(folder).await?
            {
                if reserved_placeholder {
                    take_back_reservation(self.dest_volume, &write_path, &self.state.claimed_names).await;
                }
                return Ok(self.name_taken(link, DestinationEntry::Link));
            }
            (write_dest, replaces, reserved) = (write_path, with, reserved_placeholder);
            if reserved {
                landing = LandingName::ClaimedByTheCaller;
            }
        }

        let landed = land_link(
            self.source_volume,
            &link.source,
            &target,
            self.dest_volume,
            &write_dest,
            self.state,
            staging_for(&replaces, landing),
        )
        .await;
        if landed.is_err() && reserved {
            take_back_reservation(self.dest_volume, &write_dest, &self.state.claimed_names).await;
        }
        match landed {
            Ok(()) => {
                if replaces.overwrites() {
                    created.record_overwrite();
                }
                created.record_landing(&link.source, &write_dest);
                created.record_link(write_dest, target);
                Ok(Landed::Link)
            }
            // Taken since the look a moment ago, by another name's spelling on this disk or
            // by someone else: it's theirs.
            Err(error) if matches!(error.error, VolumeError::AlreadyExists(_)) && !replaces.overwrites() => {
                Ok(self.name_taken(link, DestinationEntry::Unknown))
            }
            Err(error) => match no_content_reason(&error) {
                Some(reason) => Ok(self.nothing_to_land(link, reason)),
                None if self.leaves_out(link, replaces.overwrites(), &error).await => {
                    Ok(Landed::Skipped(LeftOut::Failed))
                }
                None => self.refused(link, error).await,
            },
        }
    }

    /// Where `link` points. No link to be made of it here is an error [`no_content_reason`]
    /// reads: the destination's file system holds none, or nothing says where it leads. ❌ Never
    /// followed, which is what [`ListedLink::Followed`] means to a walk. A 7z reads it out of a
    /// long decode, so a stop doesn't wait for the answer.
    async fn target(&self, link: &WaitingLink) -> Result<PathBuf, PathedVolumeError> {
        let volumes = [self.source_volume, self.dest_volume];
        let read = through_outages(self.state, &volumes, || async {
            self.links
                .listed(self.state, self.source_volume, self.dest_volume, &link.source)
                .await
                .at_source(&*link.source)
        });
        let read = tokio::select! {
            biased;
            () = self.state.stop_work.cancelled() => {
                return Err(volume_outage::cancelled()).at_source(&*link.source);
            }
            read = read => read?,
        };
        match read {
            ListedLink::Lands(target) => Ok(target),
            ListedLink::LeftOut => Err(not_held(&link.source)),
            ListedLink::Followed => {
                Err(VolumeError::NoContent(failed_path_text(&link.source))).at_source(&*link.source)
            }
        }
    }

    /// The skip for a link that can't be made at all.
    fn nothing_to_land(&self, link: &WaitingLink, reason: SkipReason) -> Landed {
        self.state.skips.record(failed_path_text(&link.source), SkipCause::Link);
        Landed::Skipped(LeftOut::Because(reason))
    }

    /// The skip for a link whose name something at the destination keeps.
    fn name_taken(&self, link: &WaitingLink, by: DestinationEntry) -> Landed {
        self.state.skips.record(
            failed_path_text(&link.source),
            SkipCause::Conflict {
                destination: by,
                destination_size: None,
            },
        );
        Landed::Skipped(LeftOut::AlreadyThere)
    }

    /// Asks about a name the destination refused, as for a file; any other `error` stands.
    async fn refused(&self, link: &WaitingLink, error: PathedVolumeError) -> Result<Landed, PathedVolumeError> {
        let no_hints = HashMap::new();
        let ctx = MergeCtx {
            events: self.events,
            operation_id: self.operation_id,
            config: self.config,
            state: self.state,
            apply_to_all: self.apply_to_all,
            source_hints: &no_hints,
            window: FileWindow::serial(),
            displaced: self.displaced,
            probe: None,
            locked: None,
            links: Some(self.links),
            batch: None,
            root_was_there: false,
        };
        let subject = RefusalSubject {
            source: &link.source,
            dest: &link.dest,
            source_size: Some(link.listed_size),
            source_is_directory: false,
        };
        skip_if_refused(&ctx, &subject, error).await?;
        Ok(Landed::Skipped(LeftOut::Because(SkipReason::NameRefused)))
    }

    /// Rule 4: whether `folder` and every folder above it, up to the one the person picked,
    /// is a real folder now, ❌ never a link to one.
    async fn is_a_real_folder(&self, folder: &AppPath) -> Result<bool, PathedVolumeError> {
        // The walk joins its folders under the canonical spelling of the root.
        let root = self.dest_root.to_canonical();
        let is_the_root =
            |folder: &AppPath| *folder == *self.dest_root || root.as_ref().is_ok_and(|root| *folder == **root);
        for folder in std::iter::successors(Some(folder), |folder| folder.parent()) {
            if is_the_root(folder) {
                break;
            }
            if self.kind_at(folder).await? != Some(EntryKind::Directory) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// What stands at `path`, a link as itself; `None` for nothing.
    async fn kind_at(&self, path: &AppPath) -> Result<Option<EntryKind>, PathedVolumeError> {
        let asked = through_outages(self.state, &[self.dest_volume], || async {
            self.dest_volume.entry_kind(path).await.at_destination(path)
        })
        .await;
        match asked {
            Ok(kind) => Ok(Some(kind)),
            Err(error) if matches!(error.error, VolumeError::NotFound(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Records what the pass made of `source` for the undo and the history, and, when it
    /// got through (`complete`), dates its folders and says how it ended.
    async fn settle(&self, source: HeldSource, complete: bool, outcome: &mut LinkPassOutcome) {
        let HeldSource {
            source,
            landed_at,
            created,
            progress,
            kind,
        } = source;
        let made = std::mem::take(&mut *created.files.lock_ignore_poison());
        // A link picked on its own is its source whole, so its row says where it really landed
        // (`link (1)` beside a taken name), as a picked file's does.
        let landed_at = match (&kind, made.first()) {
            (HeldKind::Link { .. }, Some(link)) => link.path.clone(),
            _ => landed_at,
        };
        if let Some((source_id, dest_id)) = self.journal_volumes.as_ref()
            && !made.is_empty()
        {
            let landed = crate::journal_landed::LandedReadBack::read_back(
                self.state.scope(),
                &**self.dest_volume,
                &landed_at,
                true,
                &made,
            )
            .await;
            journal::record_volume_transfer_source(
                self.state.scope(),
                source_id,
                self.source_volume.namer(),
                &source,
                dest_id,
                &landed_at,
                true,
                &made,
                None,
                None,
                &landed,
                created.any_overwrote(),
                &created.take_landed_from(),
            );
        }
        let made_any = !made.is_empty();
        self.copied_paths.lock_ignore_poison().extend(made);

        match kind {
            HeldKind::Folder => {
                if !complete {
                    return;
                }
                self.date_folders(created.take_held_folders()).await;
                self.displaced.landed_under(&landed_at);
                let landed_nothing = !made_any && created.left_anything_out() && !created.landed_files_before();
                if landed_nothing {
                    self.state.endings.source_left_out(true);
                }
                if created.any_failed() {
                    self.report(&source, SourceVerdict::Failed);
                } else if landed_nothing {
                    self.report(&source, SourceVerdict::Skipped(created.skip_reason()));
                } else {
                    self.report(&source, SourceVerdict::Done);
                }
            }
            HeldKind::Link { leaves } => {
                if !complete {
                    return;
                }
                if let Some(why) = created.why_left_out() {
                    outcome.bytes_done += leaves.bytes;
                    let snapshot = self.leaf_ledger.credit_skipped_source(leaves);
                    progress.tree().skip_whole(progress.node());
                    self.state.note_skipped(leaves.files, leaves.bytes);
                    self.state
                        .endings
                        .source_left_out_whole(why, leaves.is_folder, leaves.bytes);
                    self.leaf_ledger.emit(super::listed_name::label_of(&source), snapshot);
                    self.report(&source, SourceVerdict::left_out(why));
                } else {
                    self.report(&source, SourceVerdict::Done);
                }
            }
        }
        // A move out drops exactly the sources that arrived whole, links included.
        if !created.left_anything_out() {
            self.events.note_source_landed_clean(&source);
        }
    }

    /// Dates the folders the walk made, now that a link can't change a date after. Rule 4:
    /// only ones that are still real folders all the way up.
    async fn date_folders(&self, mut folders: FolderMetadata) {
        for dest in folders.destinations() {
            if !matches!(self.is_a_real_folder(&dest).await, Ok(true)) {
                folders.forget(&dest);
            }
        }
        folders.stamp(self.source_volume, self.dest_volume, self.state).await;
    }

    fn report(&self, source: &AppPath, verdict: SourceVerdict) {
        emit_source_outcome(self.events, self.operation_id, source, verdict, false);
    }
}

#[cfg(all(test, unix))] // Plants links and reads modes and dates off a real disk.
#[path = "links_last_attack_tests.rs"]
mod attack_tests;
#[cfg(all(test, unix))] // Links on a real disk, behind one that folds case.
#[path = "links_last_routes_tests.rs"]
mod routes_tests;
#[cfg(all(test, unix))] // Reads links back off a real disk, targets a Windows link can't hold among them.
#[path = "links_last_tests.rs"]
mod tests;
#[cfg(all(test, unix))] // Undoes an extract on a real disk, by Unix node numbers.
#[path = "links_last_undo_tests.rs"]
mod undo_tests;
#[cfg(all(test, windows))] // A disk that folds case by itself, and Win32's own names.
#[path = "links_last_windows_tests.rs"]
mod windows_tests;
