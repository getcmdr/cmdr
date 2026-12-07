//! A same-volume move's rename whose reply the transport cut off, settled from
//! what the volume shows once it's back (cmdr-reports#131, ERR-QYM6X).
//!
//! **The ambiguity.** A NAS stalls on a folder rename, smb2 declares the
//! silent session dead, and the rename's reply is lost with it. The server may
//! have performed it or never seen it. Failing the item there reported a move
//! that HAD landed as `device_disconnected`, and the person's Retry then met
//! the source gone and read "source not found".
//!
//! **What settles it.** The same wait every transfer step takes
//! (`../volume_outage.rs`), then one look at both ends, the way a cut-off
//! Overwrite aside is settled (`displaced_destination.rs`):
//!
//! - **Source gone, and an entry at the destination**: the rename landed. The
//!   destination name was free when the move checked it (a `force = false`
//!   rename refuses an occupied one), and a rename is atomic, so the item that
//!   left the source is the one at the name. Done.
//! - **Anything else the volume answers** (source still there, or neither end
//!   holding it): the rename runs again. It's safe to: a `force = false` rename
//!   refuses an occupied destination and a missing source, so a re-run can
//!   only do what the first one didn't, or say truthfully why it can't.
//! - **A look the share cuts off again**: wait again, within the item's
//!   outage budget.
//! - **A look the share answers with a refusal**: nothing proves the rename
//!   either way, so the item fails with that answer, ❌ never a guess.
//!
//! A wait that gives up reads as the lost connection it is
//! (`WriteOperationError::ServerConnectionLost`): whether the item moved is
//! unknown, and the wording says the connection went, not that the item
//! stayed. ❌ Never decide from timing: only the volume's typed answers count.
//!
//! **The Retry after one.** A move whose source is gone and whose destination
//! already holds an item of its name says so
//! (`WriteOperationError::SourceAlreadyAtDestination`,
//! [`name_an_item_already_moved`]), ❌ never "source not found".

use cmdr_fs::app_path::AppPath;
use std::sync::Arc;

use super::super::super::state::WriteOperationState;
use super::super::super::types::WriteOperationError;
use super::super::volume_outage::{OutageEnd, OutageFailure, StartedOn, lost_connection, wait_after_failure};
use super::preflight::{SourceHint, source_merges_as_a_directory};
use super::transfer_error::{PathRole, PathedVolumeError, failed_path_text};
use cmdr_fs::volume::{Volume, VolumeError};

/// Renames `source` onto `dest` (`force = false`), riding out a dropped
/// session: a rename cut off by the transport counts as done once the volume
/// shows it landed, and runs again once it shows it didn't.
///
/// A failure is the rename's (or the look's) own error at `source`, carrying
/// the lost connection when a wait ended the item.
///
/// A landed rename puts this operation's own entry at `dest`
/// (`placed_entries.rs`).
pub(super) async fn rename_riding_out_drops(
    state: &Arc<WriteOperationState>,
    volume: &Arc<dyn Volume>,
    source: &AppPath,
    dest: &AppPath,
) -> Result<(), PathedVolumeError> {
    let volumes = [volume];
    let mut outages = 0;
    loop {
        let mut started_on = StartedOn::now(&volumes);
        let mut error = match volume.rename(source, dest, false).await {
            Ok(()) => {
                state.placed.note_app(dest);
                return Ok(());
            }
            Err(refused) if refused.transport_fault().is_none() => {
                return Err(PathedVolumeError::new(PathRole::Source, source, refused));
            }
            Err(cut_off) => cut_off,
        };
        // The server may have performed it: wait, then ask both ends.
        let ended = loop {
            match wait_after_failure(state, &error, &volumes, &started_on, &mut outages).await {
                OutageEnd::Back => {}
                ended => break ended,
            }
            started_on = StartedOn::now(&volumes);
            match landed(volume.as_ref(), source, dest).await {
                Ok(true) => {
                    log::info!(
                        target: "copy",
                        "a rename the connection cut off had landed; counting it as moved"
                    );
                    state.placed.note_app(dest);
                    return Ok(());
                }
                // It didn't land: run it again.
                Ok(false) => break OutageEnd::Back,
                Err(look) if look.transport_fault().is_some() => error = look,
                // The share answers but won't say: nothing proves the rename
                // either way, so it ends as a give-up would.
                Err(look) => {
                    error = look;
                    break OutageEnd::NotWaitable;
                }
            }
        };
        if ended == OutageEnd::Back {
            continue;
        }
        let failure = PathedVolumeError::new(PathRole::Source, source, error);
        return Err(match ended {
            OutageEnd::Cancelled => failure.into_cancelled(),
            _ => {
                let lost = lost_connection(ended, failure.volume_error(), &volumes);
                failure.with_lost_connection(lost)
            }
        });
    }
}

/// `error` as the person should read it about a move of `source` onto `dest`:
/// a `SourceNotFound` whose item is already at `dest` (the source positively
/// gone, an entry at `dest`) becomes `SourceAlreadyAtDestination`. That's a
/// Retry of a move whose earlier rename landed unconfirmed, and "source not
/// found" would send the person hunting for data that's right where they
/// asked. Every other error, and any look that doesn't answer, stays as it was.
/// Two stats, only on that failure path.
pub(super) async fn name_an_item_already_moved(
    volume: &dyn Volume,
    source: &AppPath,
    dest: &AppPath,
    error: WriteOperationError,
) -> WriteOperationError {
    let WriteOperationError::SourceNotFound { path } = error else {
        return error;
    };
    if matches!(landed(volume, source, dest).await, Ok(true)) {
        return WriteOperationError::SourceAlreadyAtDestination {
            path,
            destination: failed_path_text(dest),
        };
    }
    WriteOperationError::SourceNotFound { path }
}

/// `preflight::source_merges_as_a_directory` for a move of `source` onto
/// `dest`, whose missing source reads through [`name_an_item_already_moved`].
pub(super) async fn moved_source_is_a_folder(
    state: &Arc<WriteOperationState>,
    volume: &Arc<dyn Volume>,
    source: &AppPath,
    dest: &AppPath,
    hint: Option<SourceHint>,
) -> Result<bool, WriteOperationError> {
    match source_merges_as_a_directory(state, volume, source, hint).await {
        Err(error) => Err(name_an_item_already_moved(volume.as_ref(), source, dest, error).await),
        answered => answered,
    }
}

/// Whether the rename landed: `source` is positively gone and `dest` holds an
/// entry. `Ok(false)` for every other answer, which a re-run of the rename
/// settles truthfully; `Err` when a look didn't answer. Both looks are
/// `entry_kind`, which never follows a link, so a moved link reads as itself.
async fn landed(volume: &dyn Volume, source: &AppPath, dest: &AppPath) -> Result<bool, VolumeError> {
    match volume.entry_kind(source).await {
        Err(VolumeError::NotFound(_)) => {}
        Ok(_) => return Ok(false),
        Err(error) => return Err(error),
    }
    match volume.entry_kind(dest).await {
        Ok(_) => Ok(true),
        Err(VolumeError::NotFound(_)) => Ok(false),
        Err(error) => Err(error),
    }
}
