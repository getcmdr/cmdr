//! Tests for the log-storm watchdog and the third-party error tally.

use super::*;
use log::Log;
use std::sync::{Arc, Mutex};

fn site(module: &'static str, line: u32) -> Site<'static> {
    Site {
        module,
        line,
        fe_target: None,
    }
}

/// What feeding a stretch of minutes produced.
#[derive(Default)]
struct Fed {
    kept: u64,
    dropped: u64,
    notices: Vec<Notice>,
}

/// Feeds `per_minute` records from `at` in each minute of `minutes`.
fn feed(watch: &StormWatch, at: Site<'_>, per_minute: u32, minutes: std::ops::Range<u32>, fed: &mut Fed) {
    for minute in minutes {
        for _ in 0..per_minute {
            let verdict = watch.observe(&at, log::Level::Debug, minute);
            if verdict.keep {
                fed.kept += 1;
            } else {
                fed.dropped += 1;
            }
            fed.notices.extend(verdict.notice);
        }
    }
}

fn trips_in(fed: &Fed) -> usize {
    fed.notices
        .iter()
        .filter(|n| matches!(n, Notice::Tripped { .. }))
        .count()
}

#[test]
fn a_steady_slow_storm_trips_once_then_samples_with_exact_summaries() {
    let watch = StormWatch::with_manual_clock();
    let storm = site("mdns_sd::service_daemon", 1234);
    let mut fed = Fed::default();
    // The `mdns-sd` shape: a line every 5 s, for three hours.
    feed(&watch, storm, 12, 0..180, &mut fed);

    assert_eq!(trips_in(&fed), 1, "one warning per site: {:?}", fed.notices);
    let Some(Notice::Tripped {
        site,
        per_minute,
        minutes,
        keep_one_in,
    }) = fed.notices.first()
    else {
        panic!("the first notice is the trip: {:?}", fed.notices);
    };
    assert_eq!(site, "mdns_sd::service_daemon:1234");
    assert_eq!((*per_minute, *minutes, *keep_one_in), (12, SLOW_TRIP_MINUTES, 12));

    // Before the trip (60 full minutes) everything passed; after it, about one a minute.
    let summaries: Vec<u64> = fed
        .notices
        .iter()
        .filter_map(|n| match n {
            Notice::Summary {
                suppressed, minutes, ..
            } => {
                assert_eq!(*minutes, SUMMARY_EVERY_MINUTES);
                Some(*suppressed)
            }
            _ => None,
        })
        .collect();
    // 120 sampled minutes make 24 summary periods; the one still open isn't summarized yet.
    assert_eq!(summaries.len(), 23, "{:?}", fed.notices);
    assert!(summaries.iter().all(|s| *s == 5 * 11), "{summaries:?}");
    let pending = watch.sites.iter().map(|s| s.suppressed.load(Relaxed)).sum::<u64>();
    assert_eq!(
        summaries.iter().sum::<u64>() + pending,
        fed.dropped,
        "every dropped line is counted"
    );
    assert_eq!(fed.kept, 60 * 12 + 120, "full rate before the trip, one a minute after");

    let report = watch.report();
    assert_eq!(report.storms.len(), 1);
    let s = &report.storms[0];
    assert_eq!(s.site, "mdns_sd::service_daemon:1234");
    assert_eq!((s.level.as_str(), s.per_minute_at_trip, s.trips), ("debug", 12, 1));
    assert_eq!(s.suppressed_lines, fed.dropped);
    assert!(s.ongoing);
}

#[test]
fn a_fast_steady_flood_trips_after_ten_minutes() {
    let watch = StormWatch::with_manual_clock();
    let mut fed = Fed::default();
    feed(&watch, site("cmdr_lib::loopy", 7), 1_000, 0..12, &mut fed);
    assert_eq!(trips_in(&fed), 1, "{:?}", fed.notices);
    assert!(matches!(
        fed.notices[0],
        Notice::Tripped {
            minutes: FAST_TRIP_MINUTES,
            ..
        }
    ));
}

#[test]
fn a_storm_that_calms_down_ends_and_a_second_one_resumes_without_a_new_warning() {
    let watch = StormWatch::with_manual_clock();
    let storm = site("cmdr_lib::loopy", 7);
    let mut fed = Fed::default();
    feed(&watch, storm, 12, 0..70, &mut fed);
    // Quiet for a minute, then one line: the storm ended.
    feed(&watch, storm, 1, 71..72, &mut fed);
    assert!(
        matches!(fed.notices.last(), Some(Notice::Ended { .. })),
        "{:?}",
        fed.notices
    );
    let after_end = watch.observe(&storm, log::Level::Debug, 72);
    assert!(after_end.keep, "a calm site logs normally again");

    feed(&watch, storm, 12, 73..140, &mut fed);
    assert_eq!(trips_in(&fed), 1, "still one warning per session");
    assert_eq!(
        fed.notices
            .iter()
            .filter(|n| matches!(n, Notice::Resumed { .. }))
            .count(),
        1
    );
    assert_eq!(watch.report().storms[0].trips, 2);
}

#[test]
fn a_burst_that_stops_never_trips() {
    let watch = StormWatch::with_manual_clock();
    let mut fed = Fed::default();
    // An indexer scan: thousands a minute, but for nine minutes, then quiet.
    feed(
        &watch,
        site("cmdr_index::indexing::aggregator", 40),
        3_000,
        0..9,
        &mut fed,
    );
    feed(
        &watch,
        site("cmdr_index::indexing::aggregator", 40),
        1,
        9..200,
        &mut fed,
    );
    // A heartbeat at 12 a minute for 59 minutes, then a gap.
    feed(&watch, site("cmdr_lib::stall_probe", 99), 12, 0..59, &mut fed);
    feed(&watch, site("cmdr_lib::stall_probe", 99), 12, 61..119, &mut fed);
    assert!(fed.notices.is_empty(), "{:?}", fed.notices);
    assert_eq!(fed.dropped, 0);
    assert!(watch.report().storms.is_empty());
}

#[test]
fn a_busy_healthy_target_with_varied_sites_and_rates_never_trips() {
    let watch = StormWatch::with_manual_clock();
    let mut fed = Fed::default();
    // Two hours of a big copy and a scan: 200 sites under one target, each logging a varying,
    // work-driven amount, thousands of lines a minute in total.
    const MODULES: [&str; 4] = [
        "cmdr_operations::transfer::copy",
        "cmdr_index::indexing::scanner",
        "cmdr_index::indexing::writer",
        "cmdr_lib::file_system::listing",
    ];
    for minute in 0..120u32 {
        for line in 0..200u32 {
            let module = MODULES[(line % 4) as usize];
            // Deterministic jitter between 0 and 99 lines a minute.
            let n = (minute.wrapping_mul(2_654_435_761).wrapping_add(line * 40_503) >> 7) % 100;
            feed(&watch, site(module, line), n, minute..minute + 1, &mut fed);
        }
    }
    assert!(fed.kept > 1_000_000, "the load is real: {}", fed.kept);
    assert!(fed.notices.is_empty(), "{:?}", fed.notices.first());
    assert_eq!(fed.dropped, 0);
}

#[test]
fn frontend_categories_are_separate_sites() {
    let watch = StormWatch::with_manual_clock();
    let a = Site {
        module: "cmdr_lib::commands::logging",
        line: 34,
        fe_target: Some("FE:fileExplorer"),
    };
    let b = Site {
        fe_target: Some("FE:settings"),
        ..a
    };
    let mut fed = Fed::default();
    feed(&watch, a, 12, 0..61, &mut fed);
    feed(&watch, b, 3, 0..61, &mut fed);
    assert_eq!(trips_in(&fed), 1);
    assert_eq!(watch.report().storms[0].site, "FE:fileExplorer");
}

#[test]
fn report_names_never_carry_text_that_isnt_code_shaped() {
    let watch = StormWatch::with_manual_clock();
    watch.count_third_party_error("reqwest::connect");
    watch.count_third_party_error("reqwest::connect");
    watch.count_third_party_error("/Users/test_user_1/secret dir");
    watch.count_third_party_error("hyper::proto");
    let report = watch.report();
    assert_eq!(
        report.third_party_errors,
        vec![
            ThirdPartyErrorCount {
                target: "reqwest::connect".into(),
                count: 2
            },
            ThirdPartyErrorCount {
                target: "<other>".into(),
                count: 1
            },
            ThirdPartyErrorCount {
                target: "hyper::proto".into(),
                count: 1
            },
        ]
    );
}

#[test]
fn third_party_targets_past_the_table_or_the_report_cap_land_in_other() {
    let watch = StormWatch::with_manual_clock();
    let names: Vec<String> = (0..ERROR_SLOTS + 5).map(|i| format!("crate_{i}::m")).collect();
    for n in &names {
        watch.count_third_party_error(n);
    }
    let report = watch.report();
    let total: u64 = report.third_party_errors.iter().map(|e| e.count).sum();
    assert_eq!(total, names.len() as u64);
    // 64 named slots and five past them; the report names 49 and folds the rest into `<other>`.
    assert_eq!(report.third_party_errors.len(), REPORT_ERROR_TARGETS_MAX);
    let other = report
        .third_party_errors
        .iter()
        .find(|e| e.target == "<other>")
        .expect("an <other> bucket");
    assert_eq!(other.count, (names.len() - (REPORT_ERROR_TARGETS_MAX - 1)) as u64);
}

/// A `log::Log` that keeps `LEVEL target  message` for each record it gets.
#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<String>>>);

impl Log for Capture {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }
    fn log(&self, record: &log::Record<'_>) {
        self.0
            .lock()
            .expect("poisoned only if a test already panicked")
            .push(format!("{} {}  {}", record.level(), record.target(), record.args()));
    }
    fn flush(&self) {}
}

fn guard() -> (StormGuard, &'static StormWatch, Capture) {
    let watch: &'static StormWatch = Box::leak(Box::new(StormWatch::with_manual_clock()));
    let capture = Capture::default();
    (StormGuard::with_watch(watch, Box::new(capture.clone())), watch, capture)
}

fn send(logger: &dyn Log, level: log::Level, target: &str, module: &str, line: u32, text: &str) {
    logger.log(
        &log::Record::builder()
            .level(level)
            .target(target)
            .module_path(Some(module))
            .line(Some(line))
            .args(format_args!("{text}"))
            .build(),
    );
}

#[test]
fn the_guard_warns_once_then_passes_one_in_n_with_its_summaries() {
    let (guard, watch, capture) = guard();
    for minute in 0..70 {
        watch.set_minute(minute);
        for _ in 0..12 {
            send(
                &guard,
                log::Level::Info,
                "mdns_sd",
                "mdns_sd::service_daemon",
                1234,
                "join failed",
            );
        }
    }
    let lines = capture.0.lock().expect("not poisoned").clone();
    let warnings: Vec<&String> = lines.iter().filter(|l| l.starts_with("WARN log_storm")).collect();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("mdns_sd::service_daemon:1234"));
    assert!(warnings[0].contains("keeping 1 in 12"));
    assert!(
        !warnings[0].contains("join failed"),
        "the warning names the site, never the text"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("INFO log_storm  suppressed 55 similar lines from mdns_sd::service_daemon:1234"))
    );
    let passed = lines.iter().filter(|l| l.ends_with("join failed")).count();
    assert_eq!(passed, 60 * 12 + 10);
}

#[test]
fn the_guard_counts_third_party_errors_and_not_ours() {
    let (guard, watch, capture) = guard();
    send(
        &guard,
        log::Level::Error,
        "reqwest",
        "reqwest::connect",
        1,
        "dns failed for /Users/test_user_1",
    );
    send(&guard, log::Level::Error, "copy", "cmdr_lib::copy", 1, "ours");
    send(&guard, log::Level::Warn, "hyper", "hyper::proto", 1, "a warning");
    let report = watch.report();
    assert_eq!(
        report.third_party_errors,
        vec![ThirdPartyErrorCount {
            target: "reqwest".into(),
            count: 1
        }]
    );
    let json = serde_json::to_string(&report).expect("serializes");
    assert!(!json.contains("test_user_1") && !json.contains("dns failed"), "{json}");
    assert_eq!(
        capture.0.lock().expect("not poisoned").len(),
        3,
        "counting drops nothing"
    );
}

#[test]
fn a_backtrace_follows_the_verdict_on_the_error_line_before_it() {
    let (guard, watch, capture) = guard();
    let bt = crate::logging::BACKTRACE_TARGET;
    for minute in 0..70 {
        watch.set_minute(minute);
        for _ in 0..12 {
            send(&guard, log::Level::Error, "copy", "cmdr_lib::copy", 9, "it broke");
            send(
                &guard,
                log::Level::Debug,
                bt,
                "cmdr_lib::error_reporter",
                140,
                "Backtrace for it",
            );
        }
    }
    let lines = capture.0.lock().expect("not poisoned").clone();
    let errors = lines.iter().filter(|l| l.ends_with("it broke")).count();
    let backtraces = lines.iter().filter(|l| l.ends_with("Backtrace for it")).count();
    assert_eq!(errors, 60 * 12 + 10, "the error site storms and gets sampled");
    assert_eq!(
        backtraces, errors,
        "each kept error keeps its backtrace, each dropped one drops it"
    );
    assert!(
        watch.report().storms.iter().all(|s| s.site == "cmdr_lib::copy:9"),
        "the backtrace line isn't a site of its own"
    );
}

/// The per-record cost. Run with
/// `cargo nextest run -p cmdr storm_watch_per_record_cost --run-ignored only --release --no-capture`.
#[test]
#[ignore = "micro-benchmark; prints a number rather than asserting one"]
fn storm_watch_per_record_cost() {
    struct Null;
    impl Log for Null {
        fn enabled(&self, _: &log::Metadata<'_>) -> bool {
            true
        }
        fn log(&self, _: &log::Record<'_>) {}
        fn flush(&self) {}
    }
    let watch: &'static StormWatch = Box::leak(Box::new(StormWatch::new()));
    let guard = StormGuard::with_watch(watch, Box::new(Null));
    let n = 5_000_000u32;
    // The same records straight into the sink, so the difference is the watchdog's own cost.
    let run = |logger: &dyn Log| {
        let started = Instant::now();
        for i in 0..n {
            logger.log(
                &log::Record::builder()
                    .level(log::Level::Debug)
                    .target("indexing::writer")
                    .module_path_static(Some("cmdr_index::indexing::writer"))
                    .line(Some(i % 64))
                    .args(format_args!("x"))
                    .build(),
            );
        }
        started.elapsed().as_nanos() / u128::from(n)
    };
    let baseline = run(std::hint::black_box(&Null as &dyn Log));
    let guarded = run(std::hint::black_box(&guard as &dyn Log));
    // nextest shows stderr with --no-capture; the log facade has no logger in a test.
    std::io::Write::write_all(
        &mut std::io::stderr(),
        format!("storm_watch: {guarded} ns per record through the guard, {baseline} ns without\n").as_bytes(),
    )
    .expect("stderr");
}
