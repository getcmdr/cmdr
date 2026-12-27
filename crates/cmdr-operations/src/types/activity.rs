//! Why a running transfer isn't moving: the live shape every progress event and status answer
//! carries. Re-exported from `types.rs`; same floor rule, ❌ nothing here may `use` a
//! `cmdr-operations` sibling.

use cmdr_operation_log::rollback::ItemsInUse;
use serde::{Deserialize, Serialize};

#[cfg(doc)]
use super::OperationStatus;

/// What a transfer is waiting on right now, derived from the live in-flight
/// table in `transfer::transfer_probe`.
///
/// The distinction that matters: parked ON PURPOSE (a user pause, a foreground
/// yield so the app stays responsive) is not the same as stuck, and calling a
/// deliberate yield a stall would train people to ignore the warning. The
/// backend classifies; the UI decides how long to wait before speaking.
///
/// Each variant names the QUESTION the operation is stuck on, ❌ never who may
/// answer it: who can answer is a property of which surfaces exist, and it
/// changes underneath this enum every time one ships (`resolve_conflict` made
/// [`Conflict`](Self::Conflict) agent-answerable without the operation changing
/// at all). `crates/cmdr-operations/DETAILS.md` § "Naming a wait".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum TransferWaitReason {
    /// Bytes are moving.
    Moving,
    /// Paused by the user.
    Paused,
    /// Every in-flight task is parked waiting for the DESTINATION to accept
    /// writes (a busy share, a device doing foreground work).
    Destination,
    /// Every in-flight task is parked waiting for the SOURCE to produce bytes.
    Source,
    /// A question is open and unanswered, and the operation is parked until
    /// somebody decides. Nearly always a clash (skip / overwrite / rename); a
    /// move's Locked items and an archive Cmdr couldn't open read the same, and
    /// `cmdr://state` names those in `pendingLockedSources` and
    /// `pendingUnopenableArchive`. The clash itself, with the
    /// `ConflictId` an answer must name, rides `cmdr://state`'s
    /// `pendingConflict` block and `WriteConflictEvent`; a hand answers through
    /// the dialog, an agent through `resolve_conflict`, and the operation is
    /// indifferent to which.
    Conflict,
    /// Nothing is moving and no task explains why. This is the shape the
    /// 2026-07-31 wedge took.
    Unknown,
    /// A volume the transfer runs on went away (a share dropped off the
    /// network) and the operation is waiting for it to come back, reconnecting
    /// on its own, for a bounded time (`transfer/volume_outage.rs`).
    /// [`TransferActivity::reconnecting_volume`] names which one.
    Reconnecting,
    /// An undo met an item something else holds (another app has it open, a
    /// server is still closing it) and gives it a moment before trying again.
    /// Seconds at most. [`TransferActivity::items_in_use`] says which one, or
    /// how many.
    InUse,
}

/// The live shape of a running transfer, on every progress event AND on
/// [`OperationStatus`], so both windows and an agent polling `cmdr://state` can
/// answer "why isn't this moving?" and "why does the counter say fewer files
/// than I can see at the destination?" from whichever one they hold.
///
/// Built from the in-flight table where there is one. An operation without one
/// still answers for the wait on a DECISION, off its own pause gate and question
/// slots (`WriteOperationState::activity`), with no count to report and no
/// stillness that isn't the answerer's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TransferActivity {
    /// Files open in the concurrency window right now. These have bytes on the
    /// destination but aren't counted in `files_done` yet, which is why the
    /// counter can honestly read lower than what a user sees on the share.
    pub in_flight: u32,
    /// Whole seconds since the operation's aggregate byte counter last moved.
    /// `0` while bytes flow and while paused (a pause isn't time spent stalled).
    pub still_for_seconds: u32,
    /// What it's waiting on. See [`TransferWaitReason`].
    pub waiting_on: TransferWaitReason,
    /// Nothing has landed yet and every file in flight is still being opened on
    /// the source: the request is out, and no byte of any file has come back.
    ///
    /// Before the first byte there's no ETA to protect, so the UI says this
    /// straight away rather than waiting out the stall notice's threshold.
    pub opening_source: bool,
    /// How fast the SOURCE's connection is receiving, in bytes per second, while
    /// the byte counter above stands still: a response on its way that hasn't
    /// finished arriving. `None` while bytes land (the ordinary rate says it
    /// all), while paused or asking a person, and whenever the source has no
    /// connection to count or nothing is arriving.
    ///
    /// Two caveats, both load-bearing. It's CONNECTION-wide, so a listing on the
    /// same share adds to it. And it's never progress: those bytes are unverified
    /// until their response completes, so ❌ never add them to a byte bar.
    pub source_inbound_bytes_per_second: Option<u64>,
    /// The display name of the volume the operation is waiting on to come
    /// back, while [`waiting_on`](Self::waiting_on) is
    /// [`Reconnecting`](TransferWaitReason::Reconnecting), and `None` otherwise.
    /// Carried here rather than looked up by the view: the queue window knows
    /// an operation's paths, not its volumes.
    pub reconnecting_volume: Option<String>,
    /// While [`reconnecting_volume`](Self::reconnecting_volume) is named: its share isn't mounted
    /// any more and Cmdr doesn't open it again by itself, so the view says that the person can.
    /// The wait goes on either way, and carries on once the share is open.
    pub reopen_by_hand: bool,
    /// What an undo is giving a moment, while [`waiting_on`](Self::waiting_on)
    /// is [`InUse`](TransferWaitReason::InUse), and `None` otherwise.
    pub items_in_use: Option<ItemsInUse>,
}

impl TransferActivity {
    /// The operation is held by a PERSON: paused, or parked on an unanswered
    /// conflict. A stall on a slow volume, a reconnect, or an unexplained wait
    /// is not: nobody can resume those by acting.
    pub fn is_held_by_a_person(&self) -> bool {
        matches!(
            self.waiting_on,
            TransferWaitReason::Paused | TransferWaitReason::Conflict
        )
    }
}
