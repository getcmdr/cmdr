//! The destination an Overwrite is replacing, held aside until whatever replaces
//! it has landed.
//!
//! Three shapes reach it. A same-volume move replaces by RENAMING, so the new
//! bytes need no temp and the only thing at risk is the entry being replaced;
//! each such aside settles the moment its one rename answers. A file→file
//! Overwrite's landing (`WriteStaging::StageOverOriginal`, on a destination
//! without a one-step replace) sets the original aside for the staged temp to
//! take its name, and settles it the moment the temp lands
//! ([`DisplacedDestination::hold_for_swap`], driven by
//! `staged_write_landing.rs`). A cross-type Overwrite (a folder landing on a
//! file, or a file on a folder) lands leaf by leaf over the rest of the
//! operation, so those asides go to the operation's [`DisplacedLedger`] and
//! settle when it ends. The local-FS twin is
//! `crates/cmdr-operations/src/overwrite.rs::DisplacedEntry`.

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use std::sync::{Arc, Mutex};

use super::super::super::in_flight_temps::{self, FileWas, ItemKind, NotOnDisk, TrackedRecord, VolumeHome};
use super::super::super::journal;
use super::super::super::put_back::put_back_on_volume;
use super::super::super::state::WriteOperationState;
use super::super::super::types::{KeptAsideReason, RecoveredOriginal, WriteOperationError};
use super::super::recovered_name::{rescue_out_of_temp_space, take_kept_originals};
use super::super::retry::WaitBudget;
use super::super::staged_paths::aside_sibling;
use super::super::volume_outage::{
    OutageEnd, OutageFailure, StartedOn, cancelled, last_look, lost_connection, run_again, wait_after_failure,
};
use super::cleanup::{TreeRemoval, remove_tree};
use super::transfer_error::{FailedAt, PathRole, PathedVolumeError, failed_path_text};
use crate::hidden_links::may_be_a_hidden_link;
use crate::share_links::{WayIn, may_hide_links, way_into};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::staging::StagingClaim;
use cmdr_fs::volume::{Presence, Volume, VolumeError};
use cmdr_operation_log::types::NotRollbackableReason;

/// The destination an Overwrite is about to replace, renamed out of the way
/// rather than deleted.
///
/// A same-volume move replaces by RENAMING the source onto the name, and a
/// rename can't clobber (`force = false`, and MTP's `force = true` doesn't
/// delete an existing dest either), so the name has to be free first. Deleting
/// to free it is what makes the gap fatal: the replacing rename is a separate
/// call, and an SMB `STATUS_SHARING_VIOLATION`, an MTP `MoveObject` refusal, or
/// a session blip fails it after the delete has already succeeded — the
/// destination gone, the source not moved. One rename aside costs one call on
/// every backend and turns that into a restore. A cross-type Overwrite has the
/// same gap, only wider: the folder replacing a file streams in over many calls,
/// any of which can fail or be cancelled.
///
/// The guard rides along so the aside stays hidden from the pane for exactly as
/// long as it is on disk. ❗ It wears the `.cmdr-temp-` marker, which
/// `cleanup.rs::reap_stale_transfer_temps` does NOT match (it reaps `.cmdr-tmp-`
/// only), so an aside nothing could put back survives for the user to find.
#[must_use = "an aside nobody settles stays under its scratch name until the next launch's sweep"]
pub(crate) struct DisplacedDestination {
    _aside: StagingClaim,
    /// The two paths in the volume's own spelling, made once ([`Self::new`]): every
    /// volume call here addresses one of them.
    aside_app: AppPathBuf,
    original_app: AppPathBuf,
    /// Whether it's a FOLDER, which only a cross-type Overwrite sets aside and
    /// which [`DisplacedDestination::discard`] has to take down as a tree.
    is_directory: bool,
    /// The ledger's record of it, so a force-quit between the rename aside and
    /// the rename that replaces it doesn't leave the user's file wearing a
    /// scratch name with nothing that knows what it is. `None` for an operation
    /// that never named its destination volume, which production always does.
    record: Option<TrackedRecord<AppPathBuf>>,
    /// What the person reads when it stays at its aside for the next sweep.
    waits_because: KeptAsideReason,
    /// Whether what replaced it is at its name, so nobody misses it where it is.
    replaced: bool,
    state: Arc<WriteOperationState>,
    /// The share's direct connection, for a folder on a mounted share: it takes a link inside as
    /// a link, where the mount calls it a folder (`../../share_links.rs`).
    direct: Option<Arc<dyn Volume>>,
    /// It may be a link that the volume's listings don't mark, which its record says too.
    hidden_link: bool,
}

/// Hand-rolled: the operation's state has no `Debug`, and the two paths are the
/// whole story.
impl std::fmt::Debug for DisplacedDestination {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DisplacedDestination")
            .field("aside", &self.aside_app)
            .field("original", &self.original_app)
            .field("is_directory", &self.is_directory)
            .finish()
    }
}

/// The direct connection a replaced folder on a mounted share goes over, `None` where `volume`
/// itself shows its links.
///
/// # Errors
///
/// As `share_links::way_into`: the folder is still in place.
async fn direct_way_out(
    state: &Arc<WriteOperationState>,
    volume: &Arc<dyn Volume>,
    folder: &AppPath,
) -> Result<Option<Arc<dyn Volume>>, WriteOperationError> {
    // Without an id there's no share to name.
    let Some(volume_id) = state.dest_volume_id().filter(|_| may_hide_links(&**volume)) else {
        return Ok(None);
    };
    let folders = [folder.to_owned()];
    let way = way_into(state.scope().host(), volume_id, &folders, state.accepts_hidden_links()).await?;
    Ok(match way {
        WayIn::AsAsked => None,
        WayIn::Direct { volume, .. } => Some(volume),
    })
}

/// Renames whatever is at `original` to a `.cmdr-temp-<uuid>` sibling, so the
/// name is free for whatever replaces it. `is_directory` is what the caller
/// knows sits there.
///
/// `Ok(None)` ⇒ nothing was there, so there is nothing to put back.
///
/// ❗ The record is VOLUME-SPACE homed, ❌ never worked out from the path: these
/// paths are the destination volume's own, and a direct SMB session's `/photos`
/// is not this Mac's. `VolumeHome` is what keeps the sweep's
/// `std::fs` off them.
///
/// ❗ **Classify before acting.** A rename that fails on the transport
/// ([`VolumeError::transport_fault`]) may have been performed by the server, so
/// the user's file may already wear the aside's name: the record stays, the
/// share is waited for, and one stat of the aside settles what happened (there:
/// set aside; gone: run the rename again). A wait that ends without the share
/// settles what it can (`settle_unfinished_aside`) and leaves the record to
/// the share's next arrival otherwise, whose sweep puts the file back. Retiring
/// it on the error left the user's file under a scratch name nothing knew.
pub(crate) async fn displace_destination(
    state: &Arc<WriteOperationState>,
    volume: &Arc<dyn Volume>,
    original_app: &AppPath,
    is_directory: bool,
) -> Result<Option<DisplacedDestination>, PathedVolumeError> {
    displace_destination_as(state, volume, original_app, is_directory, |destination| {
        ItemKind::VolumeAside { destination }
    })
    .await
}

/// [`displace_destination`] for a caller whose aside earns another rule at a sweep: `kind` makes
/// its record's kind from the place it belongs.
pub(crate) async fn displace_destination_as(
    state: &Arc<WriteOperationState>,
    volume: &Arc<dyn Volume>,
    original_app: &AppPath,
    is_directory: bool,
    kind: impl FnOnce(AppPathBuf) -> ItemKind<AppPathBuf>,
) -> Result<Option<DisplacedDestination>, PathedVolumeError> {
    // A folder aside goes as a tree once its replacement lands
    // ([`DisplacedDestination::discard`]), so one with a drive mounted inside it
    // is refused before it's set aside.
    if is_directory {
        super::super::super::mount_boundary::refuse_a_volume_mount_inside(&**volume, original_app, state)
            .await
            .map_err(|refusal| PathedVolumeError::refused(original_app, refusal))?;
    }
    let direct = if is_directory {
        direct_way_out(state, volume, original_app)
            .await
            .map_err(|refusal| PathedVolumeError::refused(original_app, refusal))?
    } else {
        None
    };
    let mut displaced =
        DisplacedDestination::recorded(state, volume, original_app, is_directory, kind(original_app.to_owned())).await;
    displaced.direct = direct;
    let volumes = [volume];
    let budget = WaitBudget::new();
    loop {
        let started_on = StartedOn::now(&volumes);
        let renaming = volume.rename(&displaced.original_app, &displaced.aside_app, false);
        let renamed = match budget.runs_again() {
            0 => renaming.await,
            _ => run_again(state, renaming).await.unwrap_or_else(|| Err(cancelled())),
        };
        let mut error = match renamed {
            Ok(()) => return Ok(Some(displaced)),
            Err(VolumeError::NotFound(_)) => {
                displaced.forget();
                return Ok(None);
            }
            // Stopped before the server answered: it may have moved.
            Err(stopped) if budget.runs_again() > 0 && matches!(stopped, VolumeError::Cancelled(_)) => {
                last_look(state, OutageEnd::Cancelled, settle_unfinished_aside(displaced, volume)).await;
                return Err(PathedVolumeError::new(PathRole::Destination, original_app, stopped));
            }
            Err(refused) if refused.transport_fault().is_none() => {
                displaced.forget();
                return Err(PathedVolumeError::new(PathRole::Destination, original_app, refused));
            }
            Err(cut_off) => cut_off,
        };
        let mut started_on = started_on;
        // The server may have performed it: wait, then ask the aside.
        let ended = loop {
            match wait_after_failure(state, &error, &volumes, &started_on, &budget).await {
                OutageEnd::Back => {}
                ended => break ended,
            }
            started_on = StartedOn::now(&volumes);
            let Some(looked) = run_again(state, volume.get_metadata(&displaced.aside_app)).await else {
                break OutageEnd::Cancelled;
            };
            match looked {
                Ok(_) => return Ok(Some(displaced)),
                Err(VolumeError::NotFound(_)) => break OutageEnd::Back,
                Err(stat) if stat.transport_fault().is_some() => error = stat,
                // The share answers but won't say: nothing proves the rename
                // either way, so it ends as a give-up would.
                Err(stat) => {
                    error = stat;
                    break OutageEnd::NotWaitable;
                }
            }
        };
        if ended == OutageEnd::Back {
            // The aside isn't there, so the rename never happened: run it again.
            continue;
        }
        last_look(state, ended, settle_unfinished_aside(displaced, volume)).await;
        let failure = PathedVolumeError::new(PathRole::Destination, original_app, error);
        return Err(match ended {
            OutageEnd::Cancelled => failure.into_cancelled(),
            _ => {
                let lost = lost_connection(ended, failure.volume_error(), &volumes);
                failure.with_lost_connection(lost)
            }
        });
    }
}

/// A rename aside the transport cut off, whose wait ended without settling it:
/// one stat decides what's left to do. Gone: it never happened, so nothing is
/// claimed. There: the user's file is on the aside with nothing replacing it,
/// so it goes back home now. Can't tell (the share is still out): the record
/// waits for the share's next arrival, whose sweep does the same.
async fn settle_unfinished_aside(displaced: DisplacedDestination, volume: &Arc<dyn Volume>) {
    match volume.get_metadata(&displaced.aside_app).await {
        Err(VolumeError::NotFound(_)) => displaced.forget(),
        Ok(_) => {
            let state = Arc::clone(&displaced.state);
            let original = displaced.original_app.clone();
            if let Some(kept) = displaced.restore(volume).await {
                log::warn!(
                    target: "copy",
                    "an Overwrite's aside couldn't go back to its name, so it's kept at {}",
                    LogPrivate::file_path(&kept.at)
                );
                state.kept_originals.lock_ignore_poison().push(kept.of(&original));
            }
        }
        Err(_) => displaced.keep_for_arrival(),
    }
}

/// The `.cmdr-temp-*` aside beside `original`, claimed as in flight: minted by the
/// app path's own split and join (`staged_paths::aside_sibling`), so a POSIX server's
/// `a\b.txt` sets aside BESIDE itself on Windows too, where `Path` minted it inside a
/// folder `a`.
fn mint_aside(original: &AppPath, state: &Arc<WriteOperationState>) -> (StagingClaim, AppPathBuf) {
    let (app, name) = aside_sibling(original, cmdr_fs::staging::scratch_uuid());
    (StagingClaim::new(name, state.liveness_token()), app)
}

/// Where [`DisplacedDestination::restore`] left an original that couldn't go
/// home, and why: the two need opposite advice, so the reason rides with the
/// path to the [`RecoveredOriginal`] the person reads.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct KeptAside {
    pub(crate) at: AppPathBuf,
    pub(crate) reason: KeptAsideReason,
}

impl KeptAside {
    /// The original that was at `path`, as the failure names it (spelled as
    /// `Path::display()` spelled it, through `failed_path_text`).
    pub(crate) fn of(&self, path: &(impl FailedAt + ?Sized)) -> RecoveredOriginal {
        RecoveredOriginal {
            path: failed_path_text(&path.failed_at()),
            kept_at: failed_path_text(&self.at),
            reason: self.reason,
        }
    }
}

impl DisplacedDestination {
    /// Holds `aside` as the place `original_app` goes, both spelled for the volume.
    fn new(
        aside: StagingClaim,
        aside_app: AppPathBuf,
        original_app: &AppPath,
        is_directory: bool,
        record: Option<TrackedRecord<AppPathBuf>>,
        state: &Arc<WriteOperationState>,
    ) -> Self {
        Self {
            aside_app,
            original_app: original_app.to_owned(),
            _aside: aside,
            is_directory,
            record,
            waits_because: KeptAsideReason::ReplaceInterrupted,
            replaced: false,
            state: Arc::clone(state),
            direct: None,
            hidden_link: false,
        }
    }

    /// The volume that takes down what was set aside: the share's direct connection for a folder
    /// on a mount that calls links folders, else `volume`, which it was set aside on.
    pub(crate) fn way_out(&self, volume: &Arc<dyn Volume>) -> Arc<dyn Volume> {
        Arc::clone(self.direct.as_ref().unwrap_or(volume))
    }

    /// Mints the aside for `original_app` and records it as `kind`, moving nothing. The line is
    /// on disk before this resolves (`track_in`), so the caller's rename can't outrun it; the
    /// rename goes ahead whether or not the line made it.
    pub(crate) async fn recorded(
        state: &Arc<WriteOperationState>,
        volume: &Arc<dyn Volume>,
        original_app: &AppPath,
        is_directory: bool,
        kind: ItemKind<AppPathBuf>,
    ) -> Self {
        let (aside, aside_app) = mint_aside(original_app, state);
        let hidden_link = may_be_a_hidden_link(&**volume, original_app).await;
        let record = match state.dest_volume_id() {
            Some(volume_id) => {
                let home = VolumeHome::new(volume_id).of_a_hidden_link(hidden_link);
                Some(in_flight_temps::track_in(state, home, kind, &aside_app).await.0)
            }
            None => None,
        };
        let mut recorded = Self::new(aside, aside_app, original_app, is_directory, record, state);
        recorded.hidden_link = hidden_link;
        recorded
    }

    /// Records this aside as `kind` from here on: the new line first, then the old one retires,
    /// so a crash in between leaves both, never neither.
    pub(crate) async fn record_as(&mut self, kind: ItemKind<AppPathBuf>) {
        let Some(volume_id) = self.state.dest_volume_id() else {
            return;
        };
        let home = VolumeHome::new(volume_id).of_a_hidden_link(self.hidden_link);
        let (record, _) = in_flight_temps::track_in(&self.state, home, kind, &self.aside_app).await;
        self.retire_record();
        self.record = Some(record);
    }

    /// Records where a file→file Overwrite's landing is about to set the user's
    /// original at `original` aside, for a replacement of `replacement_size`
    /// bytes: on disk before this resolves (`in_flight_temps::hold_aside`), so
    /// a crash after the rename aside leaves a record the sweep settles. The
    /// caller does the rename, classifying its answer the way the rest of its
    /// landing does (`staged_write_landing.rs`). `only`: the one file it may be,
    /// for the sweep to tell somebody's save that went aside with it.
    ///
    /// `home` is the staged write's own ledger home: a remote zip edit's
    /// operation names no single destination volume, so it can't come from the
    /// state. ❗ [`NotOnDisk`] means the record isn't on disk, and the original
    /// must ❌ not be renamed.
    pub(crate) async fn hold_for_swap(
        state: &Arc<WriteOperationState>,
        volume: &Arc<dyn Volume>,
        home: Option<VolumeHome>,
        original_app: &AppPath,
        replacement_size: u64,
        only: Option<FileWas>,
    ) -> Result<Self, NotOnDisk> {
        let (aside, aside_app) = mint_aside(original_app, state);
        let hidden_link = may_be_a_hidden_link(&**volume, original_app).await;
        let home = home.map(|home| home.of_a_hidden_link(hidden_link));
        let record = in_flight_temps::hold_aside(state, home, &aside_app, original_app, replacement_size, only).await?;
        Ok(Self::new(aside, aside_app, original_app, false, record, state))
    }

    /// Where the original goes (or went), as the volume addresses it.
    pub(crate) fn aside_app(&self) -> &AppPath {
        &self.aside_app
    }

    /// Nothing was set aside after all: its record goes, so nothing is claimed
    /// to be on disk that isn't.
    pub(crate) fn forget(mut self) {
        self.retire_record();
    }

    /// Nothing is at the aside any more, or never was.
    fn retire_record(&mut self) {
        if let Some(record) = self.record.take() {
            in_flight_temps::retire(&self.state, &record);
        }
    }

    /// Whether it was set aside can't be told while the share is out (or it
    /// couldn't go back): the record waits for the share's next arrival, whose
    /// sweep settles it, and the operation's failure or stop names the aside
    /// as where the original is (`WriteOperationState::kept_originals`), so the
    /// person whose file's name is empty knows where it went.
    ///
    /// ❗ Dropping it does this too: a settle cut short (a Cancel, or the limit on a
    /// last look at a server that isn't answering) leaves the original at its aside,
    /// and nobody would have known until the next launch.
    pub(crate) fn keep_for_arrival(mut self) {
        self.report_kept_at(&self.aside_app);
        self.hand_record_over();
    }

    /// The record waits for the share's next arrival; the caller names where
    /// the original is itself.
    pub(crate) fn keep_record_for_arrival(mut self) {
        self.hand_record_over();
    }

    fn hand_record_over(&mut self) {
        if let Some(record) = self.record.take() {
            self.state.endings.something_unaccounted();
            in_flight_temps::keep_for_arrival(&self.state, record);
        }
    }

    /// Notes that the original sits at `kept_at`, for the operation's terminal
    /// event to name.
    fn report_kept_at(&self, kept_at: &AppPath) {
        self.state
            .kept_originals
            .lock_ignore_poison()
            .push(RecoveredOriginal::at(&self.original_app, kept_at, self.waits_because));
    }

    /// The replacement landed, so the entry it replaced goes. Best-effort: a
    /// leftover wears the recognizable `.cmdr-temp-<uuid>` name and becomes
    /// visible in the pane once the operation ends.
    ///
    /// A folder goes as a tree, and only here: the user answered Overwrite on a
    /// prompt naming both types, and what replaced it has fully landed.
    pub(crate) async fn discard(mut self, volume: &Arc<dyn Volume>) {
        self.replaced = true;
        let removed = if self.is_directory {
            remove_tree(
                &self.way_out(volume),
                &self.aside_app,
                TreeRemoval::UserChoseOverwriteAcrossTypes,
            )
            .await
            .map_err(|e| e.error)
        } else {
            volume.delete(&self.aside_app).await
        };
        match removed {
            Ok(()) => self.retire_record(),
            Err(e) => {
                log::warn!(
                    target: "copy",
                    "couldn't remove the displaced destination at {}: {e}. It keeps its record.",
                    LogPrivate::path(&self.aside_app), e = LogError(&e)
                );
                self.keep_record_for_arrival();
            }
        }
    }

    /// The replacement landed, and what's at the aside isn't the file it was made from: somebody's
    /// save went aside with it, and this is all there is of it. So it gets a ` (recovered)` name
    /// beside the new file, which this answers. `None` when that couldn't happen: then it stays at
    /// the aside with its record, for the volume's next sweep to keep the same way.
    pub(crate) async fn keep_newer_version(mut self, volume: &Arc<dyn Volume>) -> Option<AppPathBuf> {
        self.replaced = true;
        let kept_at = rescue_out_of_temp_space(volume.as_ref(), &self.aside_app, &self.original_app).await;
        if kept_at == self.aside_app {
            self.keep_record_for_arrival();
            return None;
        }
        self.retire_record();
        Some(kept_at)
    }

    /// The rename back to its name, tried again while something else holds the file
    /// (`crate::put_back`), and never over anything.
    async fn rename_home(&self, volume: &Arc<dyn Volume>) -> Result<(), VolumeError> {
        put_back_on_volume(&self.state, volume.as_ref(), &self.aside_app, &self.original_app).await
    }

    /// The replacement couldn't take the name, so the user's file goes back to
    /// it: one rename, classified as [`restore`](Self::restore) classifies it,
    /// but with no rescue. `Some(self)` when it couldn't go back: the aside
    /// keeps the user's file and its record, for the caller to hand to the
    /// volume's next sweep, which puts it back once the name is free (or keeps
    /// it beside whatever took the name). A swap's landing wants exactly that:
    /// its new bytes leave temp space under a ` (recovered)` name, and the
    /// original, still recognizable as the aside, goes home later on its own.
    #[must_use = "an original that couldn't go back must be kept for the volume's next sweep"]
    pub(crate) async fn put_back(mut self, volume: &Arc<dyn Volume>) -> Option<Self> {
        let back = match self.rename_home(volume).await {
            Ok(()) => true,
            Err(cut_off) if cut_off.transport_fault().is_some() => matches!(
                volume.get_metadata(&self.aside_app).await,
                Err(VolumeError::NotFound(_))
            ),
            Err(e) => {
                log::warn!(
                    target: "copy",
                    "couldn't put {} back at {}: {e}",
                    LogPrivate::path(&self.aside_app),
                    LogPrivate::path(&self.original_app), e = LogError(&e)
                );
                if e.is_in_use() {
                    self.waits_because = KeptAsideReason::InUse;
                }
                false
            }
        };
        if back {
            self.retire_record();
            None
        } else {
            Some(self)
        }
    }

    /// The replacement never landed, so the user's file comes home.
    ///
    /// `None` when it did. `Some(kept)` when it couldn't, and the caller has to
    /// name `kept.at` in the failure the user reads, because it is the only
    /// place their file is. Three ways, told apart by `kept.reason`: the share
    /// stopped answering, so the bytes wait at the aside for its return
    /// ([`KeptAsideReason::ReplaceInterrupted`]); something else still holds the
    /// file after the tries, so they wait there for the next sweep, ❌ never under
    /// a ` (recovered)` name whose hold may end a moment later
    /// ([`KeptAsideReason::InUse`]); or the rename back was
    /// REFUSED (a folder holds the name), so they wear a ` (recovered)` name
    /// beside it, or the aside's if even that refused
    /// ([`KeptAsideReason::FolderTookName`]).
    ///
    /// ❗ A rename back that fails on the transport may have been performed, so
    /// one stat of the aside classifies it before anything acts on a guess: gone
    /// means it's home; there, on a share that answers, the rename runs once
    /// more; a share that doesn't answer keeps the record for its next arrival,
    /// and the bytes are where the aside is. A rescue on the raw error would
    /// report a file that was already home as kept under its scratch name.
    pub(crate) async fn restore(mut self, volume: &Arc<dyn Volume>) -> Option<KeptAside> {
        let mut result = self.rename_home(volume).await;
        if let Err(cut_off) = &result
            && cut_off.transport_fault().is_some()
        {
            match volume.get_metadata(&self.aside_app).await {
                Err(VolumeError::NotFound(_)) => result = Ok(()),
                Ok(_) => result = self.rename_home(volume).await,
                Err(_) => {
                    let at = self.aside_app.clone();
                    self.keep_record_for_arrival();
                    return Some(KeptAside {
                        at,
                        reason: KeptAsideReason::ReplaceInterrupted,
                    });
                }
            }
        }
        match result {
            Ok(()) => {
                self.retire_record();
                None
            }
            Err(e) => {
                log::warn!(
                    target: "copy",
                    "couldn't put {} back at {}: {e}",
                    LogPrivate::path(&self.aside_app),
                    LogPrivate::path(&self.original_app), e = LogError(&e)
                );
                if e.is_in_use() {
                    let at = self.aside_app.clone();
                    self.keep_record_for_arrival();
                    return Some(KeptAside {
                        at,
                        reason: KeptAsideReason::InUse,
                    });
                }
                self.state.endings.something_unaccounted();
                let kept_at = rescue_out_of_temp_space(volume.as_ref(), &self.aside_app, &self.original_app).await;
                // The rescue either gave the bytes a real name or left them on
                // the aside. Still on the aside means the sweep is the next one
                // to try, so the record stays.
                if kept_at == self.aside_app {
                    self.keep_record_for_arrival();
                } else {
                    self.retire_record();
                }
                Some(KeptAside {
                    at: kept_at,
                    reason: KeptAsideReason::FolderTookName,
                })
            }
        }
    }
}

impl Drop for DisplacedDestination {
    /// Nobody settled it: see [`DisplacedDestination::keep_for_arrival`].
    fn drop(&mut self) {
        if self.record.is_some() && !self.replaced {
            self.report_kept_at(&self.aside_app);
        }
        self.hand_record_over();
    }
}

/// The cross-type asides one cross-volume copy or move is holding, settled when
/// the operation ends.
///
/// A cross-type Overwrite isn't over when the resolver answers: a folder lands
/// leaf by leaf over the rest of the operation (and a deep clash can sit inside
/// any source), so the entry it replaced has to stay recoverable until the
/// operation knows how it ended. Op-wide rather than per source, because the
/// concurrent driver can ABANDON a source's future at its cancel deadline, and
/// an aside that lived in that future would go with it.
///
/// Each entry remembers whether its replacement LANDED (its whole top-level
/// source finished), which decides what an interrupted operation does with it
/// ([`DisplacedLedger::settle_interrupted`]).
// DEFAULT-OK: an empty ledger is the truth about an operation that has set
// nothing aside yet.
#[derive(Default)]
pub(super) struct DisplacedLedger {
    held: Mutex<Vec<Held>>,
}

struct Held {
    displaced: DisplacedDestination,
    landed: bool,
}

impl DisplacedLedger {
    /// Takes custody of an aside the resolver made.
    pub(super) fn hold(&self, displaced: DisplacedDestination) {
        let place = failed_path_text(&displaced.original_app);
        displaced.state.carry_on.note_replaced(place);
        self.held.lock_ignore_poison().push(Held {
            displaced,
            landed: false,
        });
    }

    /// The top-level source that landed at `dest_root` finished in full, so every
    /// aside at or under it was replaced by something complete.
    pub(super) fn landed_under(&self, dest_root: &AppPath) {
        for held in self.held.lock_ignore_poison().iter_mut() {
            if super::copy::at_or_under(&held.displaced.original_app, dest_root) {
                held.landed = true;
            }
        }
    }

    /// The operation COMPLETED: every aside whose replacement is in goes.
    ///
    /// ❗ A completed operation can have left the replacement out: a link with no
    /// contents, or a name the person skipped, is found out about only at its
    /// write, after the clash was answered and the entry set aside. Nothing took
    /// its name then, so it comes home, ❌ never deleted for a replacement that
    /// never came.
    pub(super) async fn discard_replaced(&self, volume: &Arc<dyn Volume>) {
        for held in self.take().into_iter().rev() {
            settle_after_landing(held.displaced, volume, &mut Vec::new()).await;
        }
    }

    /// The operation was ROLLED BACK: what replaced each entry is already gone
    /// (the reversal ran first), so each comes home, newest first. One that
    /// can't is kept beside its name under a ` (recovered)` one, and answered,
    /// as is every original a swap left at its aside (`kept_originals`).
    pub(super) async fn restore_all(
        &self,
        volume: &Arc<dyn Volume>,
        state: &WriteOperationState,
    ) -> Vec<RecoveredOriginal> {
        let mut recovered = Vec::new();
        for held in self.take().into_iter().rev() {
            restore_into(held.displaced, volume, &mut recovered).await;
        }
        recovered.extend(take_kept_originals(state));
        recovered
    }

    /// The operation was STOPPED or FAILED, which keeps everything that landed.
    ///
    /// An aside whose replacement landed in full goes, exactly as it would on
    /// success (left out there: it comes home). Every other one
    /// comes home, and when a half-built folder already holds its name it is kept
    /// beside it under a ` (recovered)` name instead, which is answered so the
    /// failure can say where it went. Run it AFTER the partial cleanup, so a
    /// name a partial was holding is free again. Every original a swap left at
    /// its aside for the drive's return is answered too (`kept_originals`).
    pub(super) async fn settle_interrupted(
        &self,
        volume: &Arc<dyn Volume>,
        state: &WriteOperationState,
    ) -> Vec<RecoveredOriginal> {
        let mut recovered = Vec::new();
        for held in self.take().into_iter().rev() {
            if held.landed {
                settle_after_landing(held.displaced, volume, &mut recovered).await;
            } else {
                restore_into(held.displaced, volume, &mut recovered).await;
            }
        }
        recovered.extend(take_kept_originals(state));
        recovered
    }

    fn take(&self) -> Vec<Held> {
        std::mem::take(&mut *self.held.lock_ignore_poison())
    }
}

/// Settles one aside whose source is done: discarded once something holds the
/// name it left, put back when nothing does ([`DisplacedLedger::discard_replaced`]).
/// A destination that can't say keeps the record, whose sweep asks again.
async fn settle_after_landing(
    displaced: DisplacedDestination,
    volume: &Arc<dyn Volume>,
    recovered: &mut Vec<RecoveredOriginal>,
) {
    match volume.presence(&displaced.original_app).await {
        Presence::Present => replaced_for_good(displaced, volume).await,
        // ❗ A stat that follows links (SFTP's) finds nothing at a broken link that
        // landed as itself, and it holds the name all the same.
        Presence::Absent => match volume.entry_kind(&displaced.original_app).await {
            Ok(_) => replaced_for_good(displaced, volume).await,
            Err(VolumeError::NotFound(_)) => restore_into(displaced, volume, recovered).await,
            Err(_) => displaced.keep_record_for_arrival(),
        },
        Presence::Unknown => displaced.keep_record_for_arrival(),
    }
}

/// Drops one aside whose replacement is in. An undo can take the replacement away, ❌ but never
/// bring back what it replaced, and no row says so: a folder's rows each name a file inside it.
async fn replaced_for_good(displaced: DisplacedDestination, volume: &Arc<dyn Volume>) {
    journal::note_not_rollbackable(displaced.state.scope(), NotRollbackableReason::Overwrote);
    displaced.discard(volume).await;
}

/// Puts one aside back, noting it in `recovered` when it had to settle for a
/// ` (recovered)` name (or, if even that refused, its scratch one).
async fn restore_into(
    displaced: DisplacedDestination,
    volume: &Arc<dyn Volume>,
    recovered: &mut Vec<RecoveredOriginal>,
) {
    let original = displaced.original_app.clone();
    if let Some(kept) = displaced.restore(volume).await {
        log::warn!(
            target: "copy",
            "kept the entry an Overwrite set aside at {} beside its name, at {}",
            LogPrivate::path(&original),
            LogPrivate::path(&kept.at)
        );
        recovered.push(kept.of(&original));
    }
}

#[cfg(test)]
#[path = "displaced_destination_tests.rs"]
mod tests;
