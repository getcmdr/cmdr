//! When a background pass over a volume may run: one at a time ([`PassCoordinator`]), and
//! spaced out while change keeps arriving ([`wait_before_next_pass`]). Shared by the
//! importance and the media scheduler, each with a coordinator of its own. Pure, so both
//! rules are unit-testable without an app or a runtime.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::VolumeId;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct PassSlot {
    running: bool,
    rerun_requested: bool,
}

/// The outcome of requesting a pass for a volume.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum BeginOutcome {
    /// No pass was running; the caller should start one now.
    Start,
    /// A pass is already running; the request set the re-run flag (coalesced).
    Coalesced,
}

/// The outcome of finishing a pass for a volume.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FinishOutcome {
    /// No re-run was requested; the volume is now idle.
    Done,
    /// A re-run was requested during the pass; the caller should run once more.
    RunAgain,
}

/// The coalescing core: one pass per volume at a time, folding concurrent requests
/// into a single re-run. Pure and lock-guarded, so the "sweep + concurrent
/// ScanCompleted ⇒ one pass" contract is unit-testable without an app or a runtime.
#[derive(Default)]
pub(crate) struct PassCoordinator {
    /// Keyed by text, not by `VolumeId`: a full pass's slot is its volume's id, and a pass that must not
    /// share it has that id plus `#live` (media's live tick) or `#incremental` (importance's rescore).
    slots: Mutex<HashMap<String, PassSlot>>,
}

impl PassCoordinator {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Request a pass for `slot_key`. Returns [`BeginOutcome::Start`] exactly when
    /// the caller should begin a pass; a request arriving while a pass runs returns
    /// [`BeginOutcome::Coalesced`] and sets the re-run flag.
    pub(crate) fn request(&self, slot_key: &str) -> BeginOutcome {
        let mut slots = self.slots.lock_ignore_poison();
        let slot = slots.entry(slot_key.to_owned()).or_default();
        if slot.running {
            slot.rerun_requested = true;
            BeginOutcome::Coalesced
        } else {
            slot.running = true;
            slot.rerun_requested = false;
            BeginOutcome::Start
        }
    }

    /// Whether a pass is currently running for `volume_id`. Drives the honest
    /// "still indexing images…" coverage state the search UI shows (a snapshot, not
    /// a subscription — the minimal per-volume enrichment signal).
    pub(crate) fn is_running(&self, volume_id: &VolumeId) -> bool {
        self.slots
            .lock_ignore_poison()
            .get(volume_id.as_str())
            .is_some_and(|slot| slot.running)
    }

    /// Finish the running pass for `slot_key`. Returns [`FinishOutcome::RunAgain`]
    /// (keeping the slot running) if a re-run was requested, else
    /// [`FinishOutcome::Done`].
    pub(crate) fn finish(&self, slot_key: &str) -> FinishOutcome {
        let mut slots = self.slots.lock_ignore_poison();
        let slot = slots.entry(slot_key.to_owned()).or_default();
        if slot.rerun_requested {
            slot.rerun_requested = false;
            FinishOutcome::RunAgain
        } else {
            slot.running = false;
            FinishOutcome::Done
        }
    }
}

/// How long to wait before the next pass of a volume may start, given when the
/// previous one for this run started. The FIRST pass of a burst
/// (`last_started == None`) runs immediately (leading edge — a real edit lands
/// promptly); each further pass while change keeps arriving waits out the window
/// (trailing edge — at most one walk per window under sustained churn). The caller
/// sleeps this long.
pub(crate) fn wait_before_next_pass(last_started: Option<Instant>, now: Instant, window: Duration) -> Duration {
    match last_started {
        // Leading edge: nothing ran yet this run, so go now.
        None => Duration::ZERO,
        // Trailing edge: wait out whatever remains of the window since the last
        // pass started (zero once the window has fully elapsed).
        Some(started) => window.saturating_sub(now.saturating_duration_since(started)),
    }
}

#[cfg(test)]
#[path = "pass_coordinator_tests.rs"]
mod tests;
