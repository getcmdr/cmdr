//! The log-storm watchdog, plus the third-party error tally error reports carry.
//!
//! [`StormGuard`] sits in the dispatch tree between the root filter and both chains, so it sees
//! every record once. Per call site (module path + line, from the `log::Record`), it counts lines
//! per minute in a fixed table of atomic slots: no lock on the per-record path. A site that holds
//! a steady rate for long enough ([`trips`]) gets ONE warning naming it, then sampling: one line
//! in N passes, the rest are counted, and every [`SUMMARY_EVERY_MINUTES`] a summary line says how
//! many were suppressed, so the log still shows the storm's shape. When the rate falls below the
//! floor, the storm ends with a last summary and the site logs normally again.
//!
//! The same guard counts `error`-level records from non-Cmdr targets, per target, with NO text:
//! a third-party line carries no `LogPrivate` markers, so its words could hold a path or a
//! server's answer. Both tallies reach error reports through [`report`].
//!
//! Thresholds and why they can't trip on healthy traffic: `DETAILS.md` § "Log-storm watchdog".

use std::sync::LazyLock;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::Instant;

/// A minute with at least this many lines from one site is "hot": one line every 10 s or faster.
/// The `mdns-sd` storm this exists for logged every 5 s (12 a minute) for 39 hours.
pub(crate) const HOT_FLOOR_PER_MINUTE: u32 = 6;
/// Consecutive hot, steady minutes before a slow storm trips.
pub(crate) const SLOW_TRIP_MINUTES: u32 = 60;
/// A minute at or above this rate (10 a second) counts toward the fast tier.
pub(crate) const FAST_FLOOR_PER_MINUTE: u32 = 600;
/// Consecutive steady minutes, all at the fast floor or above, before a fast storm trips.
pub(crate) const FAST_TRIP_MINUTES: u32 = 10;
/// "Steady": within a run, the busiest minute logs at most this many times the quietest one.
/// A wider swing restarts the run from the current minute.
pub(crate) const STEADY_RATIO: u32 = 4;
/// How often a storming site gets its "suppressed N similar lines" summary.
pub(crate) const SUMMARY_EVERY_MINUTES: u32 = 5;

/// The target every watchdog line logs under.
pub(crate) const STORM_TARGET: &str = "log_storm";
/// The module path the watchdog's own lines carry, so the file tags them as ours (`provenance`).
const STORM_MODULE: &str = module_path!();

/// Call-site slots. A session logs from a few hundred sites; a site that finds no free slot within
/// [`PROBES`] is simply not watched (its lines all pass).
const SITE_SLOTS: usize = 1024;
const PROBES: usize = 16;
/// Third-party targets counted by name; any beyond this land in one `<other>` bucket.
const ERROR_SLOTS: usize = 64;
/// How many storms and third-party targets a report lists, busiest first.
const REPORT_STORMS_MAX: usize = 20;
const REPORT_ERROR_TARGETS_MAX: usize = 50;
/// A name a report carries is this long at most, and only code-identifier characters.
const NAME_MAX_LEN: usize = 120;
const OTHER_NAME: &str = "<other>";

/// A record's call site: module path and line, plus the target for frontend lines, which all come
/// through the one bridge call in `commands/logging.rs` and are told apart by their `FE:` target.
#[derive(Clone, Copy)]
pub(crate) struct Site<'a> {
    pub(crate) module: &'a str,
    pub(crate) line: u32,
    pub(crate) fe_target: Option<&'a str>,
}

impl<'a> Site<'a> {
    pub(crate) fn of(record: &log::Record<'a>) -> Self {
        let target = record.target();
        Self {
            module: record.module_path().unwrap_or(target),
            line: record.line().unwrap_or(0),
            fe_target: target.starts_with("FE:").then_some(target),
        }
    }

    /// FNV-1a over the parts. Never 0, which marks a free slot.
    fn key(&self) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let mut eat = |bytes: &[u8]| {
            for b in bytes {
                h ^= u64::from(*b);
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
        };
        eat(self.module.as_bytes());
        eat(&self.line.to_le_bytes());
        if let Some(t) = self.fe_target {
            eat(t.as_bytes());
        }
        h.max(1)
    }

    /// How the site reads in a line or a report: `module:line`, or the frontend target.
    fn name(&self) -> String {
        match self.fe_target {
            Some(t) => safe_name(t),
            None => {
                let module = safe_name(self.module);
                if module == OTHER_NAME {
                    module
                } else {
                    format!("{module}:{}", self.line)
                }
            }
        }
    }
}

/// A code identifier as is (letters, digits, `_:.-`, at most [`NAME_MAX_LEN`]); anything else
/// becomes `<other>`. Fails closed: a target that isn't shaped like code could carry anything.
fn safe_name(raw: &str) -> String {
    let ok = !raw.is_empty()
        && raw.len() <= NAME_MAX_LEN
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b':' | b'.' | b'-'));
    if ok { raw.to_string() } else { OTHER_NAME.to_string() }
}

/// What the watchdog decided about one record.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Verdict {
    /// Whether the record goes on to the chains.
    pub(crate) keep: bool,
    /// A watchdog line to log before it, if this record crossed a boundary.
    pub(crate) notice: Option<Notice>,
}

impl Verdict {
    const KEEP: Self = Self {
        keep: true,
        notice: None,
    };
}

/// A line the watchdog itself logs.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Notice {
    /// The one warning per site per session.
    Tripped {
        site: String,
        per_minute: u32,
        minutes: u32,
        keep_one_in: u32,
    },
    /// The same site storming again later in the session.
    Resumed {
        site: String,
        per_minute: u32,
        keep_one_in: u32,
    },
    /// The periodic count of what sampling dropped.
    Summary {
        site: String,
        suppressed: u64,
        minutes: u32,
        keep_one_in: u32,
    },
    /// The rate fell below the floor; sampling stops.
    Ended { site: String, suppressed: u64 },
}

impl Notice {
    pub(crate) fn level(&self) -> log::Level {
        match self {
            Self::Tripped { .. } => log::Level::Warn,
            _ => log::Level::Info,
        }
    }

    pub(crate) fn text(&self) -> String {
        use cmdr_fs::pluralize::pluralize;
        let n = |count: u32, noun: &str| pluralize(u64::from(count), noun);
        match self {
            Self::Tripped {
                site,
                per_minute,
                minutes,
                keep_one_in,
            } => format!(
                "{site} has logged about {} a minute for {} straight; keeping 1 in {keep_one_in} of its lines from now on, with a summary every {}",
                n(*per_minute, "line"),
                n(*minutes, "minute"),
                n(SUMMARY_EVERY_MINUTES, "minute"),
            ),
            Self::Resumed {
                site,
                per_minute,
                keep_one_in,
            } => format!(
                "{site} is storming again at about {} a minute; keeping 1 in {keep_one_in}",
                n(*per_minute, "line"),
            ),
            Self::Summary {
                site,
                suppressed,
                minutes,
                keep_one_in,
            } => format!(
                "suppressed {} from {site} in the last {} (keeping 1 in {keep_one_in})",
                pluralize(*suppressed, "similar line"),
                n(*minutes, "minute"),
            ),
            Self::Ended { site, suppressed } => format!(
                "{site} calmed down; suppressed {} since the last summary",
                pluralize(*suppressed, "similar line"),
            ),
        }
    }
}

/// One call site's counters. Every field is an atomic so the per-record path takes no lock. The
/// bookkeeping at a minute boundary runs only in the thread whose `minute` CAS won, so the run
/// fields have one writer at a time; counts racing that boundary may land in the next minute,
/// which only blurs a rate by a line or two. The suppressed counts are exact.
struct Slot {
    key: AtomicU64,
    name: OnceLock<String>,
    level: AtomicU8,
    /// The minute `count` belongs to; `u32::MAX` until the first record.
    minute: AtomicU32,
    count: AtomicU32,
    /// Consecutive hot minutes, and the quietest and busiest of them.
    run: AtomicU32,
    run_low: AtomicU32,
    run_high: AtomicU32,
    /// `0` while logging normally, else the sampling stride.
    keep_one_in: AtomicU32,
    sampled: AtomicU64,
    period_start: AtomicU32,
    suppressed: AtomicU64,
    suppressed_total: AtomicU64,
    trips: AtomicU32,
    first_trip_minute: AtomicU32,
    per_minute_at_trip: AtomicU32,
}

impl Slot {
    fn new() -> Self {
        Self {
            key: AtomicU64::new(0),
            name: OnceLock::new(),
            level: AtomicU8::new(0),
            minute: AtomicU32::new(u32::MAX),
            count: AtomicU32::new(0),
            run: AtomicU32::new(0),
            run_low: AtomicU32::new(0),
            run_high: AtomicU32::new(0),
            keep_one_in: AtomicU32::new(0),
            sampled: AtomicU64::new(0),
            period_start: AtomicU32::new(0),
            suppressed: AtomicU64::new(0),
            suppressed_total: AtomicU64::new(0),
            trips: AtomicU32::new(0),
            first_trip_minute: AtomicU32::new(0),
            per_minute_at_trip: AtomicU32::new(0),
        }
    }

    fn name(&self) -> String {
        self.name.get().cloned().unwrap_or_else(|| OTHER_NAME.to_string())
    }
}

struct ErrorSlot {
    key: AtomicU64,
    name: OnceLock<String>,
    count: AtomicU64,
}

impl ErrorSlot {
    fn new() -> Self {
        Self {
            key: AtomicU64::new(0),
            name: OnceLock::new(),
            count: AtomicU64::new(0),
        }
    }
}

/// Where the watchdog's minutes come from: the process clock, or a test's hand.
enum Clock {
    Real(Instant),
    #[cfg(test)]
    Manual(AtomicU32),
}

/// The tables behind [`StormGuard`] and [`report`].
pub(crate) struct StormWatch {
    sites: Box<[Slot]>,
    errors: Box<[ErrorSlot]>,
    /// Third-party errors past the named slots.
    other_errors: AtomicU64,
    clock: Clock,
    started_unix: i64,
}

/// Whether a site whose current run is `run` minutes long, the quietest at `low`, trips.
pub(crate) fn trips(run: u32, low: u32) -> bool {
    run >= SLOW_TRIP_MINUTES || (run >= FAST_TRIP_MINUTES && low >= FAST_FLOOR_PER_MINUTE)
}

/// The sampling stride for a site logging `per_minute`: about one kept line a minute.
fn stride_for(per_minute: u32) -> u32 {
    per_minute.max(2)
}

impl StormWatch {
    fn with_clock(clock: Clock) -> Self {
        Self {
            sites: (0..SITE_SLOTS).map(|_| Slot::new()).collect(),
            errors: (0..ERROR_SLOTS).map(|_| ErrorSlot::new()).collect(),
            other_errors: AtomicU64::new(0),
            clock,
            started_unix: jiff::Timestamp::now().as_second(),
        }
    }

    pub(crate) fn new() -> Self {
        Self::with_clock(Clock::Real(Instant::now()))
    }

    #[cfg(test)]
    pub(crate) fn with_manual_clock() -> Self {
        Self::with_clock(Clock::Manual(AtomicU32::new(0)))
    }

    #[cfg(test)]
    pub(crate) fn set_minute(&self, minute: u32) {
        if let Clock::Manual(m) = &self.clock {
            m.store(minute, Relaxed);
        }
    }

    pub(crate) fn minute_now(&self) -> u32 {
        match &self.clock {
            Clock::Real(start) => u32::try_from(start.elapsed().as_secs() / 60).unwrap_or(u32::MAX - 1),
            #[cfg(test)]
            Clock::Manual(m) => m.load(Relaxed),
        }
    }

    /// The slot for `site`, claiming a free one on first sight. `None` when the table is full
    /// around it.
    fn slot_for(&self, site: &Site<'_>, level: log::Level) -> Option<&Slot> {
        let key = site.key();
        let start = (key as usize) % SITE_SLOTS;
        for i in 0..PROBES {
            let slot = &self.sites[(start + i) % SITE_SLOTS];
            let held = slot.key.load(Relaxed);
            if held == key {
                return Some(slot);
            }
            if held == 0 && slot.key.compare_exchange(0, key, Relaxed, Relaxed).is_ok() {
                let _ = slot.name.set(site.name());
                slot.level.store(level as u8, Relaxed);
                return Some(slot);
            }
            // Lost the race for this free slot to the same site: it's ours anyway.
            if slot.key.load(Relaxed) == key {
                return Some(slot);
            }
        }
        None
    }

    /// Counts one record from `site` in `minute` and decides whether it passes.
    pub(crate) fn observe(&self, site: &Site<'_>, level: log::Level, minute: u32) -> Verdict {
        let Some(slot) = self.slot_for(site, level) else {
            return Verdict::KEEP;
        };
        let seen = slot.minute.load(Relaxed);
        let mut notice = None;
        if seen != minute && slot.minute.compare_exchange(seen, minute, Relaxed, Relaxed).is_ok() {
            let finished = slot.count.swap(1, Relaxed);
            notice = self.close_minute(slot, seen, finished, minute);
        } else {
            slot.count.fetch_add(1, Relaxed);
        }
        let stride = slot.keep_one_in.load(Relaxed);
        if stride == 0 || matches!(notice, Some(Notice::Tripped { .. } | Notice::Resumed { .. })) {
            return Verdict { keep: true, notice };
        }
        let keep = slot.sampled.fetch_add(1, Relaxed) % u64::from(stride) == 0;
        if !keep {
            slot.suppressed.fetch_add(1, Relaxed);
            slot.suppressed_total.fetch_add(1, Relaxed);
        }
        Verdict { keep, notice }
    }

    /// The bookkeeping when `slot` moves from minute `old` (which saw `finished` lines) to `now`.
    fn close_minute(&self, slot: &Slot, old: u32, finished: u32, now: u32) -> Option<Notice> {
        let contiguous = old.wrapping_add(1) == now;
        let hot = finished >= HOT_FLOOR_PER_MINUTE;
        let stride = slot.keep_one_in.load(Relaxed);

        if stride != 0 {
            if !(hot && contiguous) {
                slot.keep_one_in.store(0, Relaxed);
                slot.run.store(0, Relaxed);
                let suppressed = slot.suppressed.swap(0, Relaxed);
                return Some(Notice::Ended {
                    site: slot.name(),
                    suppressed,
                });
            }
            let since = slot.period_start.load(Relaxed);
            if now.saturating_sub(since) >= SUMMARY_EVERY_MINUTES {
                let suppressed = slot.suppressed.swap(0, Relaxed);
                slot.period_start.store(now, Relaxed);
                // Follow the storm's current rate, so a faster storm doesn't keep more lines.
                slot.keep_one_in.store(stride_for(finished), Relaxed);
                return Some(Notice::Summary {
                    site: slot.name(),
                    suppressed,
                    minutes: now - since,
                    keep_one_in: stride,
                });
            }
            return None;
        }

        // A cold minute, or a hot one followed by silence, ends the run.
        if !hot || !contiguous {
            slot.run.store(0, Relaxed);
            return None;
        }
        let run = slot.run.load(Relaxed);
        let (mut run, mut low, mut high) = if run == 0 {
            (1, finished, finished)
        } else {
            (
                run + 1,
                slot.run_low.load(Relaxed).min(finished),
                slot.run_high.load(Relaxed).max(finished),
            )
        };
        if high > low.saturating_mul(STEADY_RATIO) {
            (run, low, high) = (1, finished, finished);
        }
        slot.run.store(run, Relaxed);
        slot.run_low.store(low, Relaxed);
        slot.run_high.store(high, Relaxed);
        if !trips(run, low) {
            return None;
        }

        let stride = stride_for(finished);
        slot.keep_one_in.store(stride, Relaxed);
        // The record that trips it is the kept line of its stride.
        slot.sampled.store(1, Relaxed);
        slot.period_start.store(now, Relaxed);
        slot.suppressed.store(0, Relaxed);
        let earlier_trips = slot.trips.fetch_add(1, Relaxed);
        if earlier_trips == 0 {
            slot.first_trip_minute.store(now, Relaxed);
            slot.per_minute_at_trip.store(finished, Relaxed);
            Some(Notice::Tripped {
                site: slot.name(),
                per_minute: finished,
                minutes: run,
                keep_one_in: stride,
            })
        } else {
            Some(Notice::Resumed {
                site: slot.name(),
                per_minute: finished,
                keep_one_in: stride,
            })
        }
    }

    /// Counts one `error`-level record from a third-party `target`. The text is never looked at.
    pub(crate) fn count_third_party_error(&self, target: &str) {
        let site = Site {
            module: target,
            line: 0,
            fe_target: None,
        };
        let key = site.key();
        let start = (key as usize) % ERROR_SLOTS;
        for i in 0..ERROR_SLOTS {
            let slot = &self.errors[(start + i) % ERROR_SLOTS];
            let held = slot.key.load(Relaxed);
            let ours = held == key
                || (held == 0 && slot.key.compare_exchange(0, key, Relaxed, Relaxed).is_ok() && {
                    let _ = slot.name.set(safe_name(target));
                    true
                })
                || slot.key.load(Relaxed) == key;
            if ours {
                slot.count.fetch_add(1, Relaxed);
                return;
            }
        }
        self.other_errors.fetch_add(1, Relaxed);
    }

    /// What an error report carries: every site that stormed this session, and the third-party
    /// error counts. Names and numbers only.
    pub(crate) fn report(&self) -> LogWatchReport {
        let mut storms: Vec<LogStorm> = self
            .sites
            .iter()
            .filter(|s| s.trips.load(Relaxed) > 0)
            .map(|s| LogStorm {
                site: s.name(),
                level: level_name(s.level.load(Relaxed)).to_string(),
                per_minute_at_trip: s.per_minute_at_trip.load(Relaxed),
                tripped_at: cmdr_fs::timestamps::rfc3339(
                    jiff::Timestamp::from_second(self.started_unix + i64::from(s.first_trip_minute.load(Relaxed)) * 60)
                        .unwrap_or(jiff::Timestamp::UNIX_EPOCH),
                ),
                trips: s.trips.load(Relaxed),
                suppressed_lines: s.suppressed_total.load(Relaxed),
                ongoing: s.keep_one_in.load(Relaxed) != 0,
            })
            .collect();
        storms.sort_by_key(|s| std::cmp::Reverse(s.suppressed_lines));
        storms.truncate(REPORT_STORMS_MAX);

        let mut errors: Vec<ThirdPartyErrorCount> = Vec::new();
        for slot in self.errors.iter() {
            let count = slot.count.load(Relaxed);
            if count == 0 {
                continue;
            }
            let target = slot.name.get().cloned().unwrap_or_else(|| OTHER_NAME.to_string());
            match errors.iter_mut().find(|e| e.target == target) {
                Some(e) => e.count += count,
                None => errors.push(ThirdPartyErrorCount { target, count }),
            }
        }
        // Past the report's cap, the quietest targets fold into `<other>`, so the total stays true.
        errors.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.target.cmp(&b.target)));
        let mut other = self.other_errors.load(Relaxed);
        if errors.len() > REPORT_ERROR_TARGETS_MAX - 1 {
            other += errors
                .drain(REPORT_ERROR_TARGETS_MAX - 1..)
                .map(|e| e.count)
                .sum::<u64>();
        }
        if other > 0 {
            match errors.iter_mut().find(|e| e.target == OTHER_NAME) {
                Some(e) => e.count += other,
                None => errors.push(ThirdPartyErrorCount {
                    target: OTHER_NAME.to_string(),
                    count: other,
                }),
            }
        }
        errors.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.target.cmp(&b.target)));
        LogWatchReport {
            storms,
            third_party_errors: errors,
        }
    }
}

fn level_name(level: u8) -> &'static str {
    match level {
        1 => "error",
        2 => "warn",
        3 => "info",
        4 => "debug",
        _ => "trace",
    }
}

/// The `logWatch` section of an error report's manifest.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LogWatchReport {
    /// Call sites that tripped the storm watchdog this session, most suppressed lines first.
    pub storms: Vec<LogStorm>,
    /// `error`-level records from non-Cmdr targets, counted per target. Never their text.
    pub third_party_errors: Vec<ThirdPartyErrorCount>,
}

/// One call site that stormed.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LogStorm {
    /// `module::path:line`, or a frontend `FE:category`. A code location, never log text.
    pub site: String,
    pub level: String,
    pub per_minute_at_trip: u32,
    /// When it first tripped, to the minute (UTC).
    pub tripped_at: String,
    pub trips: u32,
    pub suppressed_lines: u64,
    /// Still being sampled when the report was built.
    pub ongoing: bool,
}

/// How many `error`-level records one third-party target logged this session.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ThirdPartyErrorCount {
    pub target: String,
    pub count: u64,
}

static WATCH: LazyLock<StormWatch> = LazyLock::new(StormWatch::new);

thread_local! {
    /// Whether the last record this thread's guard watched went on to the chains.
    static LAST_KEPT: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

/// This session's storms and third-party error counts, for an error report.
pub(crate) fn report() -> LogWatchReport {
    WATCH.report()
}

/// The `log::Log` that runs the watchdog, chained under the root filter and above both chains.
pub(crate) struct StormGuard {
    watch: &'static StormWatch,
    inner: std::sync::Arc<dyn log::Log>,
    /// Writes the backtraces that reach the guard without names.
    namer: super::call_stack::StackNamer,
}

impl StormGuard {
    /// The guard for the real tree, over the process-wide tables [`report`] reads.
    pub(crate) fn new(inner: Box<dyn log::Log>) -> Self {
        Self::with_watch(&WATCH, inner)
    }

    pub(crate) fn with_watch(watch: &'static StormWatch, inner: Box<dyn log::Log>) -> Self {
        let inner: std::sync::Arc<dyn log::Log> = inner.into();
        Self {
            watch,
            namer: super::call_stack::StackNamer::new(std::sync::Arc::clone(&inner)),
            inner,
        }
    }

    fn emit(&self, notice: &Notice) {
        let text = notice.text();
        self.inner.log(
            &log::Record::builder()
                .level(notice.level())
                .target(STORM_TARGET)
                .module_path_static(Some(STORM_MODULE))
                .args(format_args!("{text}"))
                .build(),
        );
    }
}

impl log::Log for StormGuard {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        self.inner.enabled(metadata)
    }

    fn log(&self, record: &log::Record<'_>) {
        let level = record.level();
        if level == log::Level::Error && !super::provenance::is_own_module(record.module_path()) {
            self.watch.count_third_party_error(record.target());
        }
        let target = record.target();
        // A `log_error!` backtrace is kept or dropped with the error line it follows, on the
        // same thread, so a storming error site doesn't still write every backtrace.
        if target == super::BACKTRACE_TARGET {
            if LAST_KEPT.get() && !self.namer.takes_over(record) {
                self.inner.log(record);
            }
            return;
        }
        // Trace reaches no file, and the watchdog never watches itself.
        if level == log::Level::Trace || target == STORM_TARGET {
            self.inner.log(record);
            return;
        }
        let verdict = self.watch.observe(&Site::of(record), level, self.watch.minute_now());
        LAST_KEPT.set(verdict.keep);
        if let Some(notice) = &verdict.notice {
            self.emit(notice);
        }
        if verdict.keep {
            self.inner.log(record);
        }
    }

    fn flush(&self) {
        self.inner.flush();
    }
}

#[cfg(test)]
#[path = "storm_watch_tests.rs"]
mod tests;
