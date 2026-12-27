//! The asides a cross-type Overwrite leaves for the end of its operation ([`DisplacedLedger`]). A
//! `#[path]` child of `displaced_destination.rs`, whose asides it holds.

use std::sync::{Arc, Mutex};

use cmdr_fs::app_path::AppPath;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{Presence, Volume, VolumeError};
use cmdr_operation_log::types::NotRollbackableReason;

use super::super::super::super::journal;
use super::super::super::super::state::WriteOperationState;
use super::super::super::super::types::RecoveredOriginal;
use super::super::super::recovered_name::take_kept_originals;
use super::{DisplacedDestination, failed_path_text};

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
pub(in super::super) struct DisplacedLedger {
    held: Mutex<Vec<Held>>,
}

struct Held {
    displaced: DisplacedDestination,
    landed: bool,
}

impl DisplacedLedger {
    /// Takes custody of an aside the resolver made.
    pub(in super::super) fn hold(&self, displaced: DisplacedDestination) {
        let place = failed_path_text(&displaced.original_app);
        displaced.state.carry_on.note_replaced(place);
        self.held.lock_ignore_poison().push(Held {
            displaced,
            landed: false,
        });
    }

    /// The top-level source that landed at `dest_root` finished in full, so every
    /// aside at or under it was replaced by something complete.
    pub(in super::super) fn landed_under(&self, dest_root: &AppPath) {
        for held in self.held.lock_ignore_poison().iter_mut() {
            if super::super::copy::at_or_under(&held.displaced.original_app, dest_root) {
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
    pub(in super::super) async fn discard_replaced(&self, volume: &Arc<dyn Volume>) {
        for held in self.take().into_iter().rev() {
            settle_after_landing(held.displaced, volume, &mut Vec::new()).await;
        }
    }

    /// The operation was ROLLED BACK: what replaced each entry is already gone
    /// (the reversal ran first), so each comes home, newest first. One that
    /// can't is kept beside its name under a ` (recovered)` one, and answered,
    /// as is every original a swap left at its aside (`kept_originals`).
    pub(in super::super) async fn restore_all(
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
    pub(in super::super) async fn settle_interrupted(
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
