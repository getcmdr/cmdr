//! Turning one drive's index on or off, walking it again, and forgetting it.
//!
//! What `commands/indexing.rs` answers the drive's badge menu with and the agent tools' `indexing`
//! runs, so both go through the same drive-release gate. It sits above `index_host`, which names no
//! other part of the app: a start waits for an unmount (`file_system::volume::drive_release`), and a
//! forgotten drive leaves the search arenas too.

use cmdr_fs::volume::VolumeId;
use cmdr_index::{DriveIndexRefusal, IndexError, StartOutcome};
use serde::{Deserialize, Serialize};

use crate::file_system::volume::drive_release::{self, Gated, SkipReason, StartKind};
use crate::index_host::index;

/// The outcome of a per-drive "Turn on indexing" request.
///
/// The typed REFUSAL (an SMB volume that needs a direct-smb2 upgrade which can't
/// complete) rides the `Ok` channel as a variant the FE classifies by tag, never
/// by message substring — mirroring
/// `upgrade_to_smb_volume`'s `UpgradeResult`. A genuine internal failure (DB
/// open, manager spawn) is the command's `Err(String)` instead.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case", tag = "status")]
pub enum EnableIndexingOutcome {
    /// Indexing started (a scan is now running or resuming) for the volume.
    Started,
    /// A search is walking this drive right now, so the full walk can't run yet.
    /// The index remembers the request and runs it when the walk ends, so the FE
    /// says "soon", ❌ never "nothing happened" — this is the variant that stops
    /// "Rescan now" from looking like a dead button.
    DeferredUntilSearchEnds,
    /// The same promise with the drive held by a full walk of its own (a scan, or
    /// the journal replay a launch does). The queued walk runs when that one ends,
    /// so the FE says the drive is already being indexed and this one is next.
    DeferredUntilScanEnds,
    /// The master drive-indexing switch is off, so no drive may index. Transport-
    /// neutral (the master switch outranks every per-transport gate), so the FE
    /// gets ONE shape to recognize whichever drive was asked for.
    IndexingDisabled,
    /// An SMB volume couldn't be indexed yet; `reason` says why (upgrade failed,
    /// credentials needed, disconnected). The FE shows an honest status and, for
    /// `credentials_needed`, can route into the reconnect/login flow.
    Refused { reason: DriveIndexRefusal },
    /// An unmount of the drive was under way, so no start ran: it hadn't settled
    /// when the wait for it ran out (`drive_release::UNMOUNT_PENDING_WAIT`), or it
    /// landed and the drive left the mount table. ❌ Never worded as a start.
    DriveLeaving,
}

impl From<StartOutcome> for EnableIndexingOutcome {
    /// The index's typed outcome becomes the frontend's, which is the only place
    /// the two shapes meet.
    fn from(outcome: StartOutcome) -> Self {
        match outcome {
            StartOutcome::Started => Self::Started,
            StartOutcome::DeferredUntilSearchEnds => Self::DeferredUntilSearchEnds,
            StartOutcome::DeferredUntilScanEnds => Self::DeferredUntilScanEnds,
            StartOutcome::IndexingDisabled => Self::IndexingDisabled,
            StartOutcome::Refused(reason) => Self::Refused { reason },
        }
    }
}

/// Turns on indexing for a drive, as the person asking (`StartKind::UserEnable`).
/// `commands::indexing::enable_drive_index` says what the caller sees.
pub async fn enable_drive_index(volume_id: String) -> Result<EnableIndexingOutcome, String> {
    start_drive_index_as(VolumeId::from_wire(volume_id), StartKind::UserEnable).await
}

/// Start a drive's index as `kind`, holding the drive-release ticket for the whole
/// start call.
pub(crate) async fn start_drive_index_as(
    volume_id: VolumeId,
    kind: StartKind,
) -> Result<EnableIndexingOutcome, String> {
    let gated = drive_release::gate()
        .start(volume_id.as_str(), kind, || index().start_volume(&volume_id))
        .await;
    gated_outcome(&volume_id, gated)
}

/// What the caller hears about a start that went through the drive-release gate.
fn gated_outcome(
    volume_id: &VolumeId,
    gated: Gated<Result<StartOutcome, IndexError>>,
) -> Result<EnableIndexingOutcome, String> {
    match gated {
        Gated::Ran(outcome) => outcome.map(EnableIndexingOutcome::from).map_err(|e| e.to_string()),
        Gated::Skipped(SkipReason::DriveLeaving) => Ok(EnableIndexingOutcome::DriveLeaving),
        Gated::Skipped(SkipReason::AnotherStartStillRunning) => {
            Err(format!("another start of the index for {volume_id} is still running"))
        }
    }
}

/// Turns off indexing for a drive, keeping its database.
/// `commands::indexing::disable_drive_index` says what the caller sees.
pub async fn disable_drive_index(volume_id: String) -> Result<(), String> {
    let id = VolumeId::from_wire(volume_id.as_str());
    drive_release::gate()
        .disable(&volume_id, move || index().disable_volume(&id))
        .await
        .map_err(|e| e.to_string())
}

/// Deletes a drive's index, and drops its search arena.
/// `commands::indexing::forget_drive_index` says what the caller sees.
pub async fn forget_drive_index(volume_id: String) -> Result<(), String> {
    index()
        .forget_volume(&VolumeId::from_wire(volume_id.as_str()))
        .map_err(|e| e.to_string())?;
    crate::search::forget_volume(&volume_id);
    Ok(())
}

/// Walks a drive again from scratch, starting its index first when it isn't running.
/// `commands::indexing::rescan_drive_index` says what the caller sees.
pub async fn rescan_drive_index(volume_id: String) -> Result<EnableIndexingOutcome, String> {
    let volume_id = VolumeId::from_wire(volume_id);
    let gated = drive_release::gate()
        .start(volume_id.as_str(), StartKind::UserRescan, || {
            index().rescan_volume(&volume_id)
        })
        .await;
    gated_outcome(&volume_id, gated)
}
