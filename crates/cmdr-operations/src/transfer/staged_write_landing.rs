//! How a staged write's completed temp takes its final name ([`land`]), what
//! the in-flight ledgers hear as it does ([`Landing`]), the refusal rules each
//! step meets, and what a landing the transport cut off is ([`CutOffLanding`]).
//! Split out of `staged_write.rs`, which owns where a write goes; this owns how
//! it arrives. How a cut-off landing settles (`resume`, `give_up`) lives in
//! `staged_write_landing_cut_off.rs`, a swap's aside steps in
//! `staged_write_landing_aside.rs`, and its one replacing rename in
//! `staged_write_landing_one_step.rs`.

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::super::super::carry::NobodyToTell;
use super::super::super::in_flight_temps::{self, TrackedRecord};
use super::super::super::journal;
use super::super::super::state::WriteOperationState;
use super::super::interrupted_landing::{NameHeld, rename_onto_a_free_name, unless_cut_off};
use super::super::original_look::OriginalLook;
use super::super::recovered_name::{
    AfterARefusedDelete, Discarded, FinalizeFailure, LandingAftermath, discard_unplaced_temp, rescue_out_of_temp_space,
    what_a_refused_delete_left,
};
use super::super::volume::DisplacedDestination;
use super::{LandingName, Temp, home_of};
use crate::removal::placeholder::{self, Cleared};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{Volume, VolumeError, VolumeId};
use cmdr_operation_log::types::NotRollbackableReason;

#[path = "staged_write_landing_aside.rs"]
mod aside;
use aside::swap_through_an_aside;

#[path = "staged_write_landing_cut_off.rs"]
mod cut_off_landing;

#[path = "staged_write_landing_one_step.rs"]
mod one_step;
use one_step::{replace_in_one_step, temp_is_gone, took_the_free_name};

/// Why a landing didn't give the bytes their name.
#[derive(Debug)]
pub(crate) enum LandingError {
    /// It ended: whatever it left is settled in the ledgers, and the failure
    /// says where the new bytes are when the way was cleared.
    Failed(FinalizeFailure),
    /// A step met a transport fault (`VolumeError::transport_fault`), so the
    /// server may or may not have performed it. Nothing is settled yet: wait
    /// for the destination, then [`CutOffLanding::resume`], or
    /// [`CutOffLanding::give_up`] when the wait ends without it.
    CutOff(Box<CutOffLanding>),
}

/// One staged write's landing: its temp, where it's going, and where the temp
/// stands in the in-flight ledgers, told each time the landing changes what
/// the temp is.
///
/// ❗ Dropped mid-way (a task the concurrent driver let go, a cancel's drain
/// deadline), a temp recorded as a landing stays recorded and is handed to
/// the volume's next arrival, which finishes the landing: from the clearing
/// delete on it may be the destination's only copy. A swap's original held
/// aside goes to the volume's next arrival the same way, whose sweep puts it
/// back or, once the replacement is whole at the name, removes it. A temp
/// still recorded as a temp stays in the operation's in-flight set for the
/// abandoned-write sweep, which is safe: nothing it held was the only copy.
pub(super) struct Landing {
    state: Arc<WriteOperationState>,
    /// The temp, kept out of the pane until the landing settles
    /// (`cmdr_fs::staging`).
    temp: Temp,
    final_path: AppPathBuf,
    name: LandingName,
    /// See `StagedWrite::is_an_edit`.
    is_an_edit: bool,
    /// The byte count the write confirmed: what a whole temp holds.
    size: u64,
    /// The volume whose path space the temp is recorded in (the staged
    /// write's).
    home_volume: Option<VolumeId>,
    recorded: Recorded,
    /// A swap's original, from the moment its aside is recorded until the swap
    /// settles it ([`swap_through_an_aside`]).
    aside: Option<DisplacedDestination>,
    /// Set by every discard of the temp this landing asks for: a temp gone
    /// from the destination is proof of a landing only when nothing of ours
    /// deleted it.
    discard_asked: bool,
    /// A cut-off landing that's being finished: an earlier rename of this temp
    /// may still be on its way through the server.
    resumed: bool,
    /// The temp may have taken its name, and nothing says whether it did: from the moment a rename
    /// onto it goes out until its answer, or a proof, settles it. A landing that ends like this
    /// says so on the operation (`WriteOperationState::landing_in_doubt`).
    in_doubt: bool,
    /// What stood at a claimed name as [`clear_the_way`] set out to delete it,
    /// from one stat right before the delete; `None` until then, or when that
    /// stat didn't answer. Only the same entry may be cleared again on a resume
    /// (a [`CutOffLanding::resume`] with the temp still whole).
    in_the_way: Option<NameHeld>,
    /// The original the swap may replace, and no other file
    /// ([`StagedWrite::only_over`](super::StagedWrite::only_over)).
    only_over: Option<Box<OriginalLook>>,
    /// The temp as its last stat found it, for a landing that asks the server about its versions
    /// ([`Landing::whats_aside`]).
    temp_looked: Option<Box<OriginalLook>>,
}

/// Whether a swap may replace what's at its name ([`Landing::original`]).
enum Original {
    MayGo,
    /// It isn't provably the file the new bytes were made from.
    Changed,
    /// The transport cut the question off.
    CutOff(VolumeError),
}

/// Where a landing's temp stands in the in-flight ledgers.
enum Recorded {
    /// A removable copy of ours: recorded as a temp and in the operation's
    /// in-flight set, so every sweep may take it.
    Temp,
    /// On its way to a name that may be cleared: recorded as a landing (on
    /// disk before the clearing delete, `in_flight_temps::hold_for_landing`;
    /// `None` on a ledger that keeps nothing) and in no in-memory set.
    Landing(Option<TrackedRecord<AppPathBuf>>),
    /// Settled: nothing left to tell the ledgers.
    Settled,
}

impl Landing {
    pub(super) fn new(
        state: &Arc<WriteOperationState>,
        temp: Temp,
        final_path: AppPathBuf,
        name: LandingName,
        size: u64,
        home_volume: Option<VolumeId>,
    ) -> Self {
        Self {
            state: Arc::clone(state),
            temp,
            final_path,
            name,
            is_an_edit: false,
            size,
            home_volume,
            recorded: Recorded::Temp,
            aside: None,
            discard_asked: false,
            resumed: false,
            in_doubt: false,
            in_the_way: None,
            only_over: None,
            temp_looked: None,
        }
    }

    pub(super) fn temp_looked(mut self, look: Option<Box<OriginalLook>>) -> Self {
        self.temp_looked = look;
        self
    }

    pub(super) fn only_over(mut self, look: Option<Box<OriginalLook>>) -> Self {
        self.only_over = look;
        self
    }

    /// What's at the name the swap is about to take: one stat, and none for a
    /// swap that may replace whatever is there.
    async fn original(&self, dest_volume: &Arc<dyn Volume>) -> Original {
        let Some(look) = &self.only_over else {
            return Original::MayGo;
        };
        match dest_volume.fresh_metadata(&self.final_path).await {
            Ok(now) if look.is_still(&now) => Original::MayGo,
            Err(error) if error.transport_fault().is_some() => Original::CutOff(error),
            // Another file, none, or no answer: nothing proves it's the same one.
            _ => Original::Changed,
        }
    }

    /// See `StagedWrite::is_an_edit`.
    pub(super) fn saving_an_edit(mut self, is_an_edit: bool) -> Self {
        self.is_an_edit = is_an_edit;
        self
    }

    fn temp(&self) -> &AppPath {
        self.temp.app()
    }

    /// The final name as the ledgers and the logs spell it.
    fn final_path(&self) -> &AppPath {
        &self.final_path
    }

    fn home(&self) -> Option<in_flight_temps::VolumeHome> {
        home_of(self.home_volume.as_ref())
    }

    /// The temp stopped being anything of ours: it landed, or it's gone.
    fn settled(&mut self) {
        match std::mem::replace(&mut self.recorded, Recorded::Settled) {
            Recorded::Temp => in_flight_temps::retire_temp(&self.state, self.home(), self.temp.app()),
            Recorded::Landing(Some(record)) => in_flight_temps::retire(&self.state, &record),
            Recorded::Landing(None) | Recorded::Settled => {}
        }
    }

    /// [`Self::settled`], with the new file provably at its name.
    fn landed(&mut self) {
        self.in_doubt = false;
        self.settled();
    }

    /// Renames the temp onto its final name. ❗ Every landing's rename goes through here, or through
    /// [`Self::take_the_free_name`]: until its answer comes, the landing is [in doubt](Self::in_doubt).
    async fn take_the_name(&mut self, dest_volume: &Arc<dyn Volume>, force: bool) -> Result<(), VolumeError> {
        self.in_doubt = true;
        let renamed = dest_volume.rename(self.temp.app(), &self.final_path, force).await;
        if renamed.is_ok() {
            self.in_doubt = false;
        }
        renamed
    }

    /// [`Self::take_the_name`] of a name that has to be free, asked again while a lost session still
    /// holds the temp of a [resumed](Self::resumed) landing open.
    async fn take_the_free_name(&mut self, dest_volume: &Arc<dyn Volume>) -> Result<(), VolumeError> {
        self.in_doubt = true;
        let renamed = rename_onto_a_free_name(dest_volume, self.temp.app(), &self.final_path, self.resumed).await;
        if renamed.is_ok() {
            self.in_doubt = false;
        }
        renamed
    }

    /// The way to the final name is about to be cleared: the temp becomes a
    /// landing, on disk before this resolves. `false` when the record can't be
    /// confirmed on disk, and the temp stays what it was.
    async fn hold(&mut self) -> bool {
        if !matches!(self.recorded, Recorded::Temp) {
            return true;
        }
        let held =
            in_flight_temps::hold_for_landing(&self.state, self.home(), self.temp.app(), &self.final_path, self.size)
                .await;
        match held {
            Ok(record) => {
                self.recorded = Recorded::Landing(record);
                true
            }
            Err(in_flight_temps::NotOnDisk) => false,
        }
    }

    /// The temp may be the destination's only copy and the landing couldn't
    /// finish: the record stays, for the sweep that next reaches the volume,
    /// and the operation's stop names the file it's on its way to.
    fn keep_landing(&mut self) {
        if let Recorded::Landing(Some(record)) = std::mem::replace(&mut self.recorded, Recorded::Settled) {
            self.state.endings.something_unaccounted();
            in_flight_temps::keep_for_arrival(&self.state, record);
            self.state
                .kept_landings
                .lock_ignore_poison()
                .push(self.final_path.clone());
        }
    }

    /// The work stopped before a settle could prove the gone temp landed: ❌
    /// nothing counts as landed and ❌ nothing is discarded. A landing record
    /// and a swap's aside stay for the volume's next arrival, whose sweep
    /// settles them from what the share shows; a temp recorded as a temp is
    /// gone, so nothing of it is left to protect.
    fn stopped_unproven(&mut self) {
        self.state.endings.something_unaccounted();
        if matches!(self.recorded, Recorded::Temp) {
            self.settled();
        }
        self.keep_landing();
        if let Some(aside) = self.aside.take() {
            aside.keep_for_arrival();
        }
    }

    /// Nothing was cleared after all and the temp couldn't be taken away, so
    /// it's a removable copy of ours again: recorded as a temp (before the
    /// landing record goes) for the sweeps to remove.
    fn landing_back_to_temp(&mut self) {
        if let Recorded::Landing(held) = std::mem::replace(&mut self.recorded, Recorded::Temp) {
            in_flight_temps::back_to_temp(&self.state, self.home(), self.temp.app(), held);
        }
    }

    /// Takes the temp away, a copy nobody needs because nothing was cleared for
    /// it. Answers whether it's gone; a temp that isn't stays as recorded.
    async fn discard(&mut self, dest_volume: &Arc<dyn Volume>) -> bool {
        self.discard_asked = true;
        let discarded = discard_unplaced_temp(dest_volume.as_ref(), &self.temp).await;
        if discarded == Discarded::Deleted {
            self.in_doubt = false;
        }
        let gone = discarded != Discarded::StillThere;
        if gone {
            self.settled();
        }
        gone
    }

    /// The new bytes took the user's original's name (or may have): the
    /// operation stops being rollbackable now, whatever happens next, because
    /// the file an undo would restore is no longer at its name. The ONE moment
    /// an overwrite rules out rollback on a failure path: a swap that never got
    /// here put the original back, and a landed swap's journal row says so as
    /// well.
    fn original_replaced(&self) {
        journal::note_not_rollbackable(self.state.scope(), NotRollbackableReason::Overwrote);
    }
}

impl Drop for Landing {
    fn drop(&mut self) {
        if self.in_doubt {
            self.state.landing_in_doubt.store(true, Ordering::Relaxed);
            let place = &self.final_path;
            self.state
                .carry_on
                .not_sure
                .may_have_landed(|| place.wire().into_owned());
        }
        self.keep_landing();
        if let Some(aside) = self.aside.take() {
            aside.keep_for_arrival();
        }
    }
}

/// Whether a transport fault cuts the landing off for the caller's wait, or
/// meets the refusal rules like any other error (the wait already gave up).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Patience {
    Waits,
    GaveUp,
}

/// Which step a transport fault cut a landing off at, which is what the
/// settle needs to know about what may have happened.
#[derive(Debug)]
enum CutOffAt {
    /// A rename-first landing's first rename: nothing was cleared, and the
    /// temp is still a removable copy of ours. The server may have renamed it.
    FirstRename,
    /// The delete that clears a claimed name: it may have gone through. The
    /// temp is recorded as a landing. Carries the first rename's
    /// `AlreadyExists`, the error to report if the way can't be cleared.
    ClearingDelete(VolumeError),
    /// The rename onto the cleared name: the delete went through, so the temp
    /// may be the destination's only copy. The server may have renamed it.
    RenameOntoCleared,
    /// A swap's one replacing rename ([`replace_in_one_step`]): nothing was
    /// cleared, since the original is replaced in that step or not at all, so
    /// the temp is still a removable copy of ours. The server may have
    /// performed it.
    ReplacingRename,
    /// A swap's rename of the original onto its recorded aside
    /// ([`swap_through_an_aside`]): the server may have moved it. The temp is
    /// still a removable copy of ours either way, since the original is whole
    /// wherever it is.
    SettingAside,
    /// A swap's rename of the temp onto the name its original vacated: the
    /// server may have renamed it. The original is whole at its aside.
    RenameOntoAside,
}

fn cut_off(landing: Landing, at: CutOffAt, error: VolumeError) -> LandingError {
    log::info!(
        target: "copy",
        "landing: {} was cut off on the transport ({error}); settling it once the destination is back",
        LogPrivate::file_path(landing.final_path()), error = LogError(&error),
    );
    LandingError::CutOff(Box::new(CutOffLanding { landing, at, error }))
}

/// Nobody heard what became of the first rename, whatever `error` says about why. The write asked for
/// it, so [`Landing::take_the_name`] never noted that the landing is in doubt.
pub(super) fn cut_off_at_the_first_rename(mut landing: Landing, error: VolumeError) -> LandingError {
    landing.in_doubt = true;
    cut_off(landing, CutOffAt::FirstRename, error)
}

/// A landing a transport fault cut off ([`LandingError::CutOff`]): the server
/// may or may not have performed the step it was on.
pub(crate) struct CutOffLanding {
    landing: Landing,
    at: CutOffAt,
    error: VolumeError,
}

impl std::fmt::Debug for CutOffLanding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CutOffLanding")
            .field("temp", &self.landing.temp())
            .field("final_path", &self.landing.final_path())
            .field("at", &self.at)
            .field("error", &self.error)
            .finish()
    }
}

/// The source a landed file's bytes came from, for the settle's byte compare.
#[derive(Clone, Copy)]
pub(crate) struct LandingSource<'a> {
    pub(crate) volume: &'a Arc<dyn Volume>,
    pub(crate) path: &'a AppPath,
}

/// What resuming a cut-off landing came to.
pub(crate) enum Resumed {
    /// The file is whole at its name.
    Landed,
    /// Nothing proves it landed, and nothing of it is left to land: run the
    /// file again from its first byte. Carries the error that cut it off, for
    /// a caller that can't run it again.
    RunAgain(VolumeError),
    /// It ended without landing; the failure is settled as any landing's.
    Failed(FinalizeFailure),
    /// Cut off again: wait once more.
    CutOff(Box<CutOffLanding>),
    /// The work stopped (a Cancel, or a sibling's failure) while the settle
    /// compared the name against the source. A compare cut short proves
    /// nothing, so ❌ nothing counts as landed and ❌ nothing is discarded:
    /// what the landing left stays recorded for the volume's next arrival.
    Stopped,
}

impl From<Result<(), LandingError>> for Resumed {
    fn from(landed: Result<(), LandingError>) -> Self {
        match landed {
            Ok(()) => Self::Landed,
            Err(LandingError::Failed(failure)) => Self::Failed(failure),
            Err(LandingError::CutOff(cut_off)) => Self::CutOff(cut_off),
        }
    }
}

impl From<Result<(), FinalizeFailure>> for Resumed {
    fn from(ended: Result<(), FinalizeFailure>) -> Self {
        match ended {
            Ok(()) => Self::Landed,
            Err(failure) => Self::Failed(failure),
        }
    }
}

/// Moves a completed temp onto its final name.
///
/// Renames FIRST, and only clears the final name if that rename said something
/// is in the way: it usually isn't (a fresh copy, or a conflict the resolver
/// already cleared), and a speculative delete would spend one extra round trip
/// per file on SMB and MTP for nothing. The name can still be taken: a
/// `Rename` resolution's `O_EXCL` placeholder, which the second attempt clears
/// ([`clear_the_way`]), or another writer, whose file the landing refuses.
///
/// ❗ **A swap is the other way round** ([`LandingName::ReplacesOriginal`], a
/// file→file Overwrite): the original is known to be in the way. Where the
/// destination's forced rename replaces a file in ONE step
/// (`Volume::supports_atomic_replace_rename`: a local disk's `rename(2)`, SMB's
/// `ReplaceIfExists`), the swap is that rename ([`replace_in_one_step`]): the
/// name never goes empty, so the temp is never the only copy and nothing needs
/// recording as a landing. Everywhere else the original is renamed ASIDE first,
/// under a record, the temp renamed onto the empty name, and only then is the
/// aside deleted ([`swap_through_an_aside`]): the original stays whole until the
/// new bytes are whole at its name, and ❌ never `rename(force)` there, because
/// MTP's doesn't delete what's there and can make a duplicate, and SFTP's may
/// delete it in a step of its own. The moment the new bytes take the name (or
/// may have), the operation stops being rollbackable
/// ([`Landing::original_replaced`]): the file an undo would restore is no
/// longer at it.
///
/// ❗ **Only `AlreadyExists` earns the delete**, and this is the difference
/// between a transient blip and a destroyed file. A rename over a network
/// backend fails for plenty of reasons that say nothing about the destination:
/// the session blinked, the server refused, SFTP v3 collapsed an errno into its
/// one catch-all code. Clearing the way on every `Err` would delete a file the
/// user still has and then report the blip that "justified" it. It also covers a
/// backend that can delete but not rename, which would otherwise destroy the
/// destination and answer `NotSupported`.
///
/// ❗ **And only a name the CALLER claimed**, which is the other half of the
/// same question. `AlreadyExists` says something is in the way; only
/// [`LandingName`] says whose it is, and a claimed name is cleared only of the
/// empty placeholder the caller put there. Under
/// [`LandingName::ExpectedFree`] nothing resolved a conflict for this write, so
/// what's in the way is the user's file and a policy nobody applied to it: the
/// landing reports the clash and leaves both sides alone. A case-insensitive
/// destination is where that happens without any race — `Report.docx` renaming
/// onto a stored `report.docx` — and clearing the way there replaced files under
/// a Skip.
///
/// ❗ **A landing that fails with nothing cleared takes its temp away at once.**
/// The name still holds what it held, the source still holds the new bytes, and
/// a complete `.cmdr-tmp-*` of ours in the user's folder would otherwise wait
/// an hour for the stale-temp reap (`recovered_name::discard_unplaced_temp`).
/// That covers a rename refused for any reason but `AlreadyExists`, a clash on
/// a name the caller believed free, a claimed name whose delete was refused
/// with the name still taken, and a swap whose original went back to its name.
/// When the way was CLEARED and the rename then failed anyway, the temp is the
/// only complete copy at the destination, so it is never deleted: it leaves temp
/// space instead ([`LandingAftermath::NewDataKeptAt`]).
///
/// ❗ **Classify before acting.** A step that fails on the transport
/// ([`VolumeError::transport_fault`]) may have been performed by the server,
/// so the landing is cut off right there ([`LandingError::CutOff`]): no
/// discard, no refused-delete stat, no rescue. Any of those would run on
/// whatever session answers next (a sibling's fresh one, when the error was the
/// old session's) and act on a guess: discard a temp that landed, read the name
/// as still taken and throw the only copy away, or park new bytes under
/// ` (recovered)` for a blip. The caller waits and settles
/// ([`CutOffLanding`]); the refusal rules run only for a refusal, or once the
/// wait gave up.
///
/// ❗ **Before it clears a claimed name, the temp is re-recorded as a landing**
/// (`in_flight_temps::hold_for_landing`): on disk as an `ItemKind::Landing` at
/// the write's size before the delete goes out, and out of the operation's
/// in-flight set, so no in-operation sweep may delete it and a crash leaves a
/// record the sweep finishes the landing from. ❗ **And before a swap moves the
/// original aside, the aside is recorded** (`in_flight_temps::hold_aside`, an
/// `ItemKind::FileAside` at the write's size): a crash leaves a record the sweep
/// puts the original back from, or, once the replacement is whole at the name,
/// removes the aside by. When either record can't be confirmed on disk, nothing
/// is moved: the landing fails as a refusal with nothing cleared, the original
/// in place. A landing that ends unsure, or is cut off and never resumed,
/// leaves its records for the sweep.
pub(super) async fn land(dest_volume: &Arc<dyn Volume>, mut landing: Landing) -> Result<(), LandingError> {
    if landing.name == LandingName::ReplacesOriginal {
        // A swap ends the undo (`Overwrote`): the new bytes take the original's name. An
        // operation that must stay rollbackable refuses it BEFORE it touches the name, and
        // takes its temp away, so the original is whole and nothing is renamed.
        if landing.state.requires_rollbackable() {
            landing.discard(dest_volume).await;
            return Err(LandingError::Failed(
                VolumeError::AlreadyExists(landing.final_path.wire().into_owned()).into(),
            ));
        }
        let in_one_step = match landing.is_an_edit {
            true => dest_volume.supports_atomic_replace_rename(),
            false => match crate::hidden_links::replaces_in_one_step(dest_volume.as_ref(), &landing.final_path).await {
                Ok(in_one_step) => in_one_step,
                // Nothing was touched yet, so the landing starts over from here.
                Err(fault) => return Err(cut_off(landing, CutOffAt::FirstRename, fault)),
            },
        };
        if in_one_step {
            return replace_in_one_step(dest_volume, landing).await;
        }
        return Box::pin(swap_through_an_aside(dest_volume, landing)).await;
    }
    match landing.take_the_free_name(dest_volume).await {
        Ok(()) => landing.settled(),
        Err(first) => return after_the_first_rename(dest_volume, landing, first).await,
    }
    Ok(())
}

/// [`land`] from the answer `first` to its first rename, which a write that asked
/// for the rename itself comes with (`staged_write_arrival.rs`).
pub(super) async fn after_the_first_rename(
    dest_volume: &Arc<dyn Volume>,
    mut landing: Landing,
    first: VolumeError,
) -> Result<(), LandingError> {
    landing.in_doubt = true;
    if first.transport_fault().is_some() {
        return Err(cut_off(landing, CutOffAt::FirstRename, first));
    }
    // ❗ The rename that was cut off can go through after the settle looked (a WebDAV
    // server that takes a minute to move a big file), and this one then meets our own
    // file. And a server can refuse a rename it performed: one sent twice under the hood, its
    // first answer lost. The proof is the settle's: the temp gone, the name at our size.
    match took_the_free_name(dest_volume, &landing).await {
        Ok(true) => {
            landing.landed();
            return Ok(());
        }
        Ok(false) => {}
        Err(stat) => return Err(cut_off(landing, CutOffAt::FirstRename, stat)),
    }
    if !matches!(first, VolumeError::AlreadyExists(_)) {
        landing.discard(dest_volume).await;
        return Err(LandingError::Failed(first.into()));
    }
    if matches!(landing.name, LandingName::ExpectedFree | LandingName::FreeInFreshFolder) {
        log::warn!(
            target: "copy",
            "staged write: {} is taken by something nobody resolved a conflict for; \
             leaving it alone and taking our temp {} away.",
            LogPrivate::file_path(landing.final_path()),
            LogPrivate::file_path(landing.temp()),
        );
        landing.discard(dest_volume).await;
        return Err(LandingError::Failed(first.into()));
    }
    clear_the_way(dest_volume, landing, first, Patience::Waits).await
}

/// The landing's cleared-way tail for a claimed name: note what's in the way,
/// record the temp as a landing, clear the final name, and rename the temp onto
/// it. `first` is the first rename's `AlreadyExists`, the error to report if the
/// way can't be cleared.
///
/// ❗ **Only our own EMPTY placeholder is cleared** (`removal/placeholder.rs`): anything else in the way,
/// or a name one stat can't describe, is someone else's, and the landing
/// refuses as for a clash nobody resolved. That stat's note ([`NameHeld`]) also
/// lets a resume clear again only the same entry (`#576`). A stat the transport
/// cuts off cuts the landing off as a first rename: nothing was cleared yet.
async fn clear_the_way(
    dest_volume: &Arc<dyn Volume>,
    mut landing: Landing,
    first: VolumeError,
    patience: Patience,
) -> Result<(), LandingError> {
    landing.in_the_way = match dest_volume.get_metadata(&landing.final_path).await {
        Ok(entry) if placeholder::judge(&entry) == Cleared::Yes => Some(NameHeld::of(&entry)),
        // Gone already: nothing to clear, and nothing a resume could match, so
        // a resume never clears the name again.
        Err(VolumeError::NotFound(_)) => None,
        Err(error) if patience == Patience::Waits && error.transport_fault().is_some() => {
            return Err(cut_off(landing, CutOffAt::FirstRename, error));
        }
        _ => {
            log::warn!(
                target: "copy",
                "staged write: {} holds something that isn't our empty placeholder; \
                 leaving it alone and taking our temp {} away.",
                LogPrivate::file_path(landing.final_path()),
                LogPrivate::file_path(landing.temp()),
            );
            landing.discard(dest_volume).await;
            return Err(LandingError::Failed(first.into()));
        }
    };
    if !landing.hold().await {
        log::warn!(
            target: "copy",
            "landing: couldn't confirm the landing record for {} on disk, so {} stays where it is",
            LogPrivate::file_path(landing.temp()),
            LogPrivate::file_path(landing.final_path()),
        );
        landing.discard(dest_volume).await;
        return Err(LandingError::Failed(landing_not_recorded()));
    }
    match dest_volume.delete(&landing.final_path).await {
        Ok(()) | Err(VolumeError::NotFound(_)) => {}
        Err(error) if patience == Patience::Waits && error.transport_fault().is_some() => {
            return Err(cut_off(landing, CutOffAt::ClearingDelete(first), error));
        }
        Err(refused) => return after_a_refused_delete(dest_volume, landing, first, refused, patience).await,
    }
    rename_onto_cleared(dest_volume, landing, patience).await
}

/// The refusal for a landing whose record couldn't be confirmed on disk:
/// nothing was cleared, and the original (or whatever held the name) is where
/// it was. Typed ([`LandingAftermath::NotRecorded`]), so the dialog words it;
/// the `IoError` is a diagnostic for the logs, ❌ never shown.
fn landing_not_recorded() -> FinalizeFailure {
    FinalizeFailure {
        error: VolumeError::IoError {
            message: "the landing record couldn't be confirmed on disk".to_owned().into(),
            raw_os_error: None,
        },
        aftermath: Some(LandingAftermath::NotRecorded),
    }
}

/// Another app's file is at the name of the original the swap was to replace: it stays, and
/// the temp goes. Only for a swap that has moved nothing yet.
async fn original_changed(dest_volume: &Arc<dyn Volume>, mut landing: Landing) -> LandingError {
    log::info!(
        target: "copy",
        "landing: {} isn't the file the edit read any more, so it stays",
        LogPrivate::file_path(landing.final_path()),
    );
    if let Some(aside) = landing.aside.take() {
        // A move aside that was cut off can still go through, so its record waits for a sweep,
        // which drops one with nothing at its aside.
        match landing.resumed {
            true => aside.keep_record_for_arrival(),
            false => aside.forget(),
        }
    }
    landing.discard(dest_volume).await;
    LandingError::Failed(FinalizeFailure {
        error: VolumeError::IoError {
            message: "the original changed while it was being edited".to_owned().into(),
            raw_os_error: None,
        },
        aftermath: Some(LandingAftermath::OriginalChanged),
    })
}

/// The delete of what's in the way answered `refused`: one stat says whether
/// the name is still taken (the server can act and the answer still be lost).
async fn after_a_refused_delete(
    dest_volume: &Arc<dyn Volume>,
    mut landing: Landing,
    first: VolumeError,
    refused: VolumeError,
    patience: Patience,
) -> Result<(), LandingError> {
    match what_a_refused_delete_left(dest_volume.as_ref(), &landing.final_path).await {
        AfterARefusedDelete::Gone => rename_onto_cleared(dest_volume, landing, patience).await,
        // Couldn't clear the way, so nothing was lost: the destination still
        // holds whatever was in the way, and the temp is a spare copy.
        AfterARefusedDelete::StillThere => {
            log::warn!(
                target: "copy",
                "landing: {} still holds what was in the way after a refused delete ({refused}); \
                 taking the temp {} away",
                LogPrivate::file_path(landing.final_path()),
                LogPrivate::file_path(landing.temp()), refused = LogError(&refused),
            );
            if !landing.discard(dest_volume).await {
                landing.landing_back_to_temp();
            }
            Err(LandingError::Failed(first.into()))
        }
        // Maybe cleared, maybe not: the temp may be the only copy, so the
        // landing record stays for the sweep to finish or rescue.
        AfterARefusedDelete::Unknown => {
            landing.keep_landing();
            Err(LandingError::Failed(first.into()))
        }
    }
}

/// The way is clear: rename the temp onto the final name.
async fn rename_onto_cleared(
    dest_volume: &Arc<dyn Volume>,
    mut landing: Landing,
    patience: Patience,
) -> Result<(), LandingError> {
    match landing.take_the_name(dest_volume, false).await {
        Ok(()) => {
            landing.settled();
            Ok(())
        }
        Err(error) if patience == Patience::Waits && error.transport_fault().is_some() => {
            Err(cut_off(landing, CutOffAt::RenameOntoCleared, error))
        }
        Err(error) => Err(LandingError::Failed(rescue(dest_volume, landing, error).await)),
    }
}

/// ❗ The way is cleared and the bytes couldn't take the name, so the temp is
/// now the only complete copy of a file with nothing at its destination — and
/// it wears a `.cmdr-tmp-*` name `cleanup.rs::reap_stale_transfer_temps`
/// matches once nothing records it. Get it out of temp space and report where
/// it went. A rescue that couldn't rename either leaves the bytes on the temp,
/// recorded.
async fn rescue(dest_volume: &Arc<dyn Volume>, mut landing: Landing, error: VolumeError) -> FinalizeFailure {
    landing.state.endings.something_unaccounted();
    let (temp, name) = (landing.temp(), landing.final_path());
    let new_data_at = rescue_out_of_temp_space(dest_volume.as_ref(), temp, name, &NobodyToTell).await;
    if *new_data_at == *landing.temp() {
        // ❗ All that holds the new bytes now. A swap's temp is still recorded
        // as a temp (its original went aside, never cleared), and a temp is
        // what the abandoned-write sweep deletes on sight: it becomes a
        // landing first.
        landing.hold().await;
        landing.keep_landing();
    } else {
        // It was there to be renamed away, so it never took its name.
        landing.in_doubt = false;
        landing.settled();
        // Whoever ends up reporting this (the item's own failure, or a stop
        // or a failure drain that swallows it) names where the bytes went.
        landing
            .state
            .rescued_landings
            .lock_ignore_poison()
            .push(new_data_at.clone());
    }
    FinalizeFailure {
        error,
        aftermath: Some(LandingAftermath::NewDataKeptAt(new_data_at)),
    }
}

/// Whether `final_path` holds a file of exactly `size` bytes. `Err` when the
/// transport cut the question off, which is no answer.
pub(super) async fn holds_our_size(
    dest_volume: &Arc<dyn Volume>,
    final_path: &AppPath,
    size: u64,
) -> Result<bool, VolumeError> {
    let entry = unless_cut_off(dest_volume.get_metadata(final_path).await)?;
    Ok(entry.is_some_and(|entry| !entry.is_directory && !entry.is_symlink && entry.size == Some(size)))
}
