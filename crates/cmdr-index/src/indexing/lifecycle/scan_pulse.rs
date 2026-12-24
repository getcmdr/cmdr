//! The scan pulse: one INFO line a minute while a whole-volume local walk runs.
//!
//! A rescan in place of a big drive takes four to ten minutes and logged nothing
//! between "reconcile rescan" and "complete", so a walk sitting in one slow subtree
//! read exactly like a stalled one (2026-12-07: 738,837 dirs in 576 s, zero lines
//! in between). The pulse says how far the walk got, how fast it's going right now,
//! and where it is.
//!
//! It rides the `ScanProgressReporter`'s 500 ms tick, reads only counters the walk
//! already keeps (`ScanProgress`), and is pure over an injected `now`, so its
//! cadence is pinned without sleeping.

use std::time::{Duration, Instant};

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::pluralize::{pluralize, pluralize_with};
use cmdr_fs::volume::VolumeId;

use crate::indexing::scanner::ScanProgress;

/// How often the pulse logs.
pub(super) const PULSE_INTERVAL: Duration = Duration::from_secs(60);

/// Which walk a pulse speaks for, which decides its name and whether it has
/// changes to report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PulseWalk {
    /// The truncating parallel walk: it only adds, so there are no changes to count.
    FreshScan,
    /// The rescan in place, which diffs each directory against the index.
    Reconcile,
}

/// What the walk's counters say at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PulseSample {
    pub dirs_listed: u64,
    pub entries_seen: u64,
    /// `(added, removed, updated)`.
    pub changes: (u64, u64, u64),
    pub current_dir: Option<String>,
}

impl PulseSample {
    /// Read the walk's live counters.
    pub(super) fn of(progress: &ScanProgress) -> Self {
        let snap = progress.snapshot();
        Self {
            dirs_listed: progress
                .walk
                .dirs_scanned_counter()
                .load(std::sync::atomic::Ordering::Relaxed),
            entries_seen: snap.entries_scanned,
            changes: progress.changes.totals(),
            current_dir: progress.walk.current_dir_slot().lock_ignore_poison().clone(),
        }
    }
}

/// One due pulse: the sample plus the rates the line reports.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct PulseLine {
    pub walk: PulseWalk,
    pub sample: PulseSample,
    pub elapsed: Duration,
    /// Directories per second over the interval since the last line.
    pub dirs_per_sec: f64,
}

impl PulseLine {
    /// Log the line at INFO.
    pub(super) fn log(&self, volume_id: &VolumeId) {
        let name = match self.walk {
            PulseWalk::FreshScan => "local scan",
            PulseWalk::Reconcile => "local reconcile",
        };
        let changes = match self.walk {
            PulseWalk::FreshScan => String::new(),
            PulseWalk::Reconcile => {
                let (added, removed, updated) = self.sample.changes;
                format!(", +{added} -{removed} ~{updated}")
            }
        };
        let current = self.sample.current_dir.as_deref().unwrap_or("");
        log::info!(
            "{}: still walking '{volume_id}' after {}s: {} listed, {} seen{changes}, {:.0} dirs/s over the last {}s, now in {}",
            name, // allowed-log-private: a fixed walk name, not a user value
            self.elapsed.as_secs(),
            pluralize(self.sample.dirs_listed, "dir"),
            pluralize_with(self.sample.entries_seen, "entry", "entries"),
            self.dirs_per_sec,
            PULSE_INTERVAL.as_secs(),
            LogPrivate::dir_path(current),
        );
    }
}

/// The pulse's clock and the last line's position.
#[derive(Debug)]
pub(super) struct ScanPulse {
    walk: PulseWalk,
    started: Instant,
    last_at: Instant,
    last_dirs: u64,
}

impl ScanPulse {
    /// A pulse for a walk that started at `now`.
    pub(super) fn new(walk: PulseWalk, now: Instant) -> Self {
        Self {
            walk,
            started: now,
            last_at: now,
            last_dirs: 0,
        }
    }

    /// The line due at `now`, if one is. `sample` runs only then, so the
    /// current-dir lock and its string clone cost one per minute.
    pub(super) fn observe(&mut self, now: Instant, sample: impl FnOnce() -> PulseSample) -> Option<PulseLine> {
        let since_last = now.saturating_duration_since(self.last_at);
        if since_last < PULSE_INTERVAL {
            return None;
        }
        let sample = sample();
        let dirs_per_sec = sample.dirs_listed.saturating_sub(self.last_dirs) as f64 / since_last.as_secs_f64();
        self.last_at = now;
        self.last_dirs = sample.dirs_listed;
        Some(PulseLine {
            walk: self.walk,
            sample,
            elapsed: now.saturating_duration_since(self.started),
            dirs_per_sec,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(dirs: u64) -> PulseSample {
        PulseSample {
            dirs_listed: dirs,
            entries_seen: dirs * 10,
            changes: (1, 2, 3),
            current_dir: Some("/Users/test_user_1/slow".into()),
        }
    }

    #[test]
    fn the_pulse_stays_quiet_until_a_minute_passes() {
        let start = Instant::now();
        let mut pulse = ScanPulse::new(PulseWalk::Reconcile, start);
        assert!(pulse.observe(start, || sample(0)).is_none());
        assert!(
            pulse
                .observe(start + PULSE_INTERVAL - Duration::from_millis(500), || sample(10))
                .is_none()
        );
        let line = pulse
            .observe(start + PULSE_INTERVAL, || sample(6_000))
            .expect("a minute in, the pulse logs");
        assert_eq!(line.elapsed, PULSE_INTERVAL);
        assert_eq!(line.sample.current_dir.as_deref(), Some("/Users/test_user_1/slow"));
    }

    #[test]
    fn the_rate_covers_only_the_interval_since_the_last_line() {
        let start = Instant::now();
        let mut pulse = ScanPulse::new(PulseWalk::Reconcile, start);
        let first = pulse.observe(start + PULSE_INTERVAL, || sample(6_000)).expect("first");
        assert!((first.dirs_per_sec - 100.0).abs() < 1e-9);
        assert!(
            pulse
                .observe(start + PULSE_INTERVAL + Duration::from_secs(30), || sample(7_000))
                .is_none(),
            "the next line waits a whole interval after the last one"
        );
        // A walk parked in one slow subtree: 60 dirs in the next minute.
        let second = pulse
            .observe(start + 2 * PULSE_INTERVAL, || sample(6_060))
            .expect("second");
        assert!((second.dirs_per_sec - 1.0).abs() < 1e-9);
        assert_eq!(second.elapsed, 2 * PULSE_INTERVAL);
    }

    #[test]
    fn the_sample_is_taken_only_when_a_line_is_due() {
        let start = Instant::now();
        let mut pulse = ScanPulse::new(PulseWalk::FreshScan, start);
        let mut taken = 0;
        let _ = pulse.observe(start + Duration::from_secs(1), || {
            taken += 1;
            sample(1)
        });
        assert_eq!(taken, 0);
    }

    #[test]
    fn a_whole_volume_walks_counters_feed_the_sample() {
        let progress = ScanProgress::new();
        progress.walk.entering(std::path::Path::new("/a"));
        progress.walk.entering(std::path::Path::new("/a/b"));
        progress.changes.record(4, 5, 6);
        progress.changes.record(1, 0, 0);
        let sample = PulseSample::of(&progress);
        assert_eq!(sample.dirs_listed, 2);
        assert_eq!(sample.changes, (5, 5, 6));
        assert_eq!(sample.current_dir.as_deref(), Some("/a/b"));
    }
}
