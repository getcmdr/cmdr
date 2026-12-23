//! What a volume says about itself while its walk waits for another one to end.

use cmdr_fs::ignore_poison::IgnorePoison;

use super::IndexManager;
use crate::indexing::events::{ActivityPhase, set_phase_for};
use crate::indexing::lifecycle::freshness::{Freshness, FreshnessEvent};
use crate::indexing::lifecycle::signals::apply_freshness_event_on;
use crate::indexing::writer::WriteMessage;

impl IndexManager {
    /// Say honestly that this volume waits for its walk: a start, or a rescan the index asked
    /// for itself (`registry_rescan.rs`), found another walk still holding the drive (one the
    /// last stop cancelled, or a search's), and that walk's ending runs this volume's
    /// (`rescan_request.rs`).
    ///
    /// - **Never `Fresh`**: a journaled volume loads as fresh on the promise of a replay
    ///   that isn't running, a rescan took its watcher down first, and nothing watches it. So it goes stale, and its rows with it
    ///   (the epoch bump). A volume loaded `Stale` already is, and one with no finished walk
    ///   keeps the `Scanning` its start announced: its first walk is on its way.
    /// - **No running step**: whatever the walk in the way last reported, nothing works on
    ///   THIS index until its own walk starts.
    pub(in crate::indexing::lifecycle) fn report_the_wait(&self) {
        if *self.freshness.lock_ignore_poison() == Some(Freshness::Fresh) {
            let _ = self.writer.send(WriteMessage::BumpCurrentEpoch);
            apply_freshness_event_on(
                &self.freshness,
                self.events.as_ref(),
                &self.volume_id,
                FreshnessEvent::WatcherDied,
            );
        }
        set_phase_for(
            self.events.as_ref(),
            &self.volume_id,
            ActivityPhase::Idle,
            "waiting for the walk that still holds the drive",
        );
    }
}
