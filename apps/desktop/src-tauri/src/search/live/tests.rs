//! What a live run does with what the walk hands it: the union, the batching,
//! the cap, and every terminal state.
//!
//! The read itself isn't here — it's a plain channel, which is exactly how a run
//! hears of the reads it follows. Real reads of real folders are
//! `crates/cmdr-index/src/indexing/ground_read/`, what's kept of them is
//! `search/ground/tests.rs`, and the whole of it is `search/execute/tests.rs`.

use cmdr_fs::testing::test_volume_id;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::time::{Duration, Instant};

use cmdr_index::{GroundEntry, GroundOutcome, GroundRootSeen};
use cmdr_search::run::BATCH_ROWS;

use super::events::CollectorSearchEventSink;
use super::*;
use crate::search::excludes::HiddenMatches;
use crate::search::types::{PatternType, SearchQuery};

// ── Fixtures ─────────────────────────────────────────────────────────

/// A run built without the registry, so a test never supersedes another's.
/// Registry behavior has its own tests (`cmdr_search::run`'s, over a fresh
/// `SearchRuns`); a test here that registers takes [`test_registry_lock`].
fn run_for_test(volume_id: &VolumeId) -> Arc<LiveRun> {
    LiveRun::detached(&format!("run-{volume_id}"), volume_id)
}

/// A plain substring query for `stem`, with the system-directory tier off unless
/// a test asks for it.
fn query(stem: &str) -> SearchQuery {
    SearchQuery {
        name_pattern: Some(stem.to_string()),
        pattern_type: PatternType::Glob,
        min_size: None,
        max_size: None,
        modified_after: None,
        modified_before: None,
        is_directory: None,
        include_paths: None,
        exclude_dir_names: None,
        include_path_ids: None,
        tags: Vec::new(),
        count_only: false,
        skip_index: false,
        limit: 30,
        case_sensitive: Some(false),
        exclude_system_dirs: Some(false),
        sort_by: None,
    }
}

/// A walked file at the walker's `native` path (no app path: the walk reports the OS's own).
fn covered_file(native: &str) -> CoveredEntry {
    CoveredEntry {
        path: std::path::PathBuf::from(native),
        is_directory: false,
        is_symlink: false,
        logical_size: Some(10),
        physical_size: Some(10),
        modified_at: Some(1),
    }
}

fn indexed_row(path: &str) -> SearchResultEntry {
    SearchResultEntry {
        name: path.rsplit('/').next().unwrap_or(path).to_string(),
        path: path.to_string(),
        parent_path: "/".to_string(),
        is_directory: false,
        size: Some(10),
        modified_at: Some(1),
        icon_id: "file".to_string(),
        tags: Vec::new(),
        entry_id: 7,
        shown_size: Default::default(),
    }
}

/// A read's news: these entries.
fn found(entries: Vec<CoveredEntry>) -> GroundNews {
    let entries = (1..).zip(entries).map(|(id, entry)| GroundEntry {
        id,
        parent: 0,
        repeats_a_hardlink: false,
        entry,
    });
    let batch = GroundBatch {
        entries: entries.collect(),
        ..GroundBatch::default()
    };
    (0, News::Batch(Arc::new(batch)))
}

/// A read's news: it's over.
fn ended(outcome: GroundOutcome) -> GroundNews {
    (0, News::Ended(outcome))
}

/// How a read that got to the end of everything ends.
fn to_the_end() -> GroundOutcome {
    GroundOutcome {
        finished: true,
        ..GroundOutcome::default()
    }
}

/// How a read ends that got to the end having given up on a folder in there: "completed, and still
/// short" (Accepted difference 9).
fn to_the_end_but_gave_up() -> GroundOutcome {
    GroundOutcome {
        abandoned_ground: true,
        ..to_the_end()
    }
}

/// `count` reads the run wants everything from.
fn reads(count: usize) -> Vec<Reading> {
    (0..count)
        .map(|_| Reading {
            roots: Folders::of(&["/".to_string()]),
            ..Reading::default()
        })
        .collect()
}

/// Drive `messages` through a run, and report what the sink saw.
struct Driven {
    ending: WalkEnding,
    /// Whether the walk gave up on ground it started, independent of `ending`.
    abandoned_ground: bool,
    sink: Arc<CollectorSearchEventSink>,
}

/// Everything a walked entry is judged by, built for one query.
struct Judged {
    compiled: CompiledQuery,
    excludes: ExcludeRules,
    answered: HashSet<u64>,
    passed_over: Folders,
    asked_tags: Option<AskedTags>,
}

impl Judged {
    fn new(query: &SearchQuery) -> Self {
        let compiled = CompiledQuery::compile(
            query,
            crate::search::matcher::Evaluator::LiveWalk,
            &crate::search::NameRules::host(),
            None,
        )
        .expect("the test queries all narrow something");
        let excludes = ExcludeRules::from_query(
            query,
            compiled.case_insensitive(),
            crate::search::NameRules::host().fold,
        )
        .expect("the test excludes compile");
        Self {
            compiled,
            excludes,
            answered: HashSet::new(),
            passed_over: Folders::default(),
            asked_tags: AskedTags::of(query),
        }
    }

    fn judge(&self) -> WalkJudge<'_> {
        WalkJudge {
            compiled: &self.compiled,
            excludes: &self.excludes,
            volume_root: None,
            home_dir: None,
            answered: &self.answered,
            passed_over: &self.passed_over,
            asked_tags: self.asked_tags.as_ref(),
            read_tags: &crate::search::disk_tags::read,
        }
    }
}

/// Run the pump over a channel a test feeds, with `indexed` standing in for the
/// covered half.
fn drive(
    run: &Arc<LiveRun>,
    query: &SearchQuery,
    indexed: Vec<SearchResultEntry>,
    indexed_total: u32,
    feed: impl FnOnce(&SyncSender<GroundNews>) + Send + 'static,
) -> Driven {
    let sink = Arc::new(CollectorSearchEventSink::default());
    let judged = Judged::new(query);
    let (tx, rx) = sync_channel(8);
    let feeder = std::thread::spawn(move || feed(&tx));

    let mut stream = ResultStream::new(run, sink.as_ref(), query);
    stream.add_indexed(indexed, indexed_total, HiddenMatches::default());
    let walked = follow(&rx, &reads(1), &judged.judge(), &mut stream);
    stream.finish(CoverageFacts {
        walk_abandoned_ground: walked.abandoned_ground,
        ..CoverageFacts::new(walked.ending, CoverageKind::Live, run.volume_id.clone())
    });
    feeder.join().expect("the feeder thread");
    Driven {
        ending: walked.ending,
        abandoned_ground: walked.abandoned_ground,
        sink,
    }
}

// ── The union ────────────────────────────────────────────────────────

#[test]
fn the_two_halves_make_one_answer_with_nothing_shown_twice() {
    // The covered half comes from the index and the rest from the walk, and the
    // partition is what keeps them apart. The race it can't rule out — a file
    // indexed between the frontier query and the walk reaching it — would show
    // the same file twice and count it twice, which is what the bounded seen-set
    // insures against.
    let run = run_for_test(&test_volume_id("union"));
    let q = query("report");
    let driven = drive(&run, &q, vec![indexed_row("/covered/report-1.pdf")], 1, |tx| {
        tx.send(found(vec![
            covered_file("/walked/report-2.pdf"),
            // The same file the index already answered for.
            covered_file("/covered/report-1.pdf"),
            covered_file("/walked/notes.txt"),
        ]))
        .expect("send");
        tx.send(ended(to_the_end())).expect("send");
    });

    assert_eq!(driven.ending, WalkEnding::Completed);
    let paths: Vec<String> = driven.sink.rows().into_iter().map(|row| row.path).collect();
    assert_eq!(
        paths,
        vec!["/covered/report-1.pdf", "/walked/report-2.pdf"],
        "the index half first, then what the walk added, each once"
    );
    let complete = driven.sink.complete.lock_ignore_poison();
    assert_eq!(
        complete[0].match_count, 2,
        "and the count is the union's, not the sum of the two halves"
    );
    assert!(
        !complete[0].coverage.capped,
        "a run that showed everything it found doesn't claim it was cut short"
    );
}

#[test]
fn a_walked_entry_is_judged_by_the_matcher_and_the_exclusions_alike() {
    // The live half applies BOTH: the compiled query (`matcher.rs`) and the scope
    // exclusions (`excludes.rs`), so a drive being unindexed can't turn a filter
    // off. Here the system-directory tier is on, so the match inside
    // `node_modules` is out and the one beside it is in.
    let run = run_for_test(&test_volume_id("judged"));
    let q = SearchQuery {
        exclude_system_dirs: Some(true),
        ..query("report")
    };
    let driven = drive(&run, &q, Vec::new(), 0, |tx| {
        tx.send(found(vec![
            covered_file("/p/node_modules/report.pdf"),
            covered_file("/p/src/report.pdf"),
            covered_file("/p/src/unrelated.txt"),
        ]))
        .expect("send");
        tx.send(ended(to_the_end())).expect("send");
    });

    let paths: Vec<String> = driven.sink.rows().into_iter().map(|row| row.path).collect();
    assert_eq!(paths, vec!["/p/src/report.pdf"]);
}

#[test]
fn a_walked_match_only_the_system_tier_hides_is_counted_apart() {
    // The dialog's "N matches hidden in boring folders" counts what turning the
    // tier off brings back. A match the user's `!vendor` also hides isn't one.
    let run = run_for_test(&test_volume_id("hidden-tier"));
    let q = SearchQuery {
        exclude_system_dirs: Some(true),
        exclude_dir_names: Some(vec!["vendor".to_string()]),
        ..query("report")
    };
    let driven = drive(&run, &q, Vec::new(), 0, |tx| {
        tx.send(found(vec![
            covered_file("/p/dist/report.pdf"),
            covered_file("/p/vendor/node_modules/report.pdf"),
            covered_file("/p/src/report.pdf"),
        ]))
        .expect("send");
        tx.send(ended(to_the_end())).expect("send");
    });

    let complete = driven.sink.complete.lock_ignore_poison();
    assert_eq!(complete[0].coverage.hidden_by_excludes, 2);
    assert_eq!(complete[0].coverage.hidden_in_system_dirs, 1);
}

// ── Superseding (Decision 11) ────────────────────────────────────────

#[test]
fn a_query_refined_mid_walk_drops_the_batches_and_keeps_the_walk() {
    // The TDD anchor for Decision 11, in the shape it happens: a walk is running
    // and streaming when the user refines the query. Everything already sent
    // stands; everything found after belongs to a question nobody is asking any
    // more; and the READ runs to the end, so the refined query joins it rather than
    // starting over.
    //
    // Draining after the supersede is not politeness: the channel is bounded, so a
    // run that stopped taking news would park a read others may follow.
    let _serialized = test_registry_lock();
    let first = register(
        "run-1",
        &test_volume_id("supersede-volume"),
        RunOrigin::Dialog { order: 1 },
    );
    let q = SearchQuery {
        limit: 1000,
        ..query("report")
    };
    let sink = Arc::new(CollectorSearchEventSink::default());
    let judged = Judged::new(&q);
    let (tx, rx) = sync_channel(8);

    let watcher = Arc::clone(&sink);
    let refined = Arc::clone(&first);
    let feeder = std::thread::spawn(move || {
        // A full batch, so it goes out on the row rule rather than the timer.
        let first: Vec<CoveredEntry> = (0..BATCH_ROWS)
            .map(|i| covered_file(&format!("/walked/report-before-{i:03}.pdf")))
            .collect();
        tx.send(found(first)).expect("send");
        // Refine only once those results are genuinely on screen, or the test
        // would be asserting about a batch the run never got to see.
        cmdr_fs::testing::wait_until(Duration::from_secs(5), "the first batch to reach the frontend", || {
            watcher.rows().len() == BATCH_ROWS
        });

        // The user types. A new run registers, superseding this one.
        let _second = register(
            "run-2",
            &test_volume_id("supersede-volume"),
            RunOrigin::Dialog { order: 2 },
        );
        assert!(!refined.wants_events(), "the newer run supersedes the older one");
        assert!(!refined.is_cancelled(), "❌ and does NOT stop its walk");

        tx.send(found(vec![covered_file("/walked/report-after.pdf")]))
            .expect("a superseded run still reads its walk");
        tx.send(ended(to_the_end())).expect("send");
    });

    let mut stream = ResultStream::new(&first, sink.as_ref(), &q);
    let walked = follow(&rx, &reads(1), &judged.judge(), &mut stream);
    let ending = walked.ending;
    feeder.join().expect("the feeder thread");

    assert_eq!(ending, WalkEnding::Completed, "the walk ran to the end");
    let paths: Vec<String> = sink.rows().into_iter().map(|row| row.path).collect();
    assert_eq!(paths.len(), BATCH_ROWS, "what it found before the refinement stands");
    assert!(
        !paths.iter().any(|path| path.contains("after")),
        "and what came after is dropped: {paths:?}"
    );
    stream.finish(CoverageFacts::new(
        ending,
        CoverageKind::Live,
        test_volume_id("supersede-volume"),
    ));
    assert!(
        sink.complete.lock_ignore_poison().is_empty(),
        "and a superseded run has no last word either"
    );
    deregister("run-1");
    deregister("run-2");
}

#[test]
fn a_read_that_is_on_more_than_the_run_asked_for_shows_only_what_it_asked() {
    // Two searches of two folders can be on one read, and neither may see the other's.
    let run = run_for_test(&test_volume_id("narrower"));
    let q = query("report");
    let sink = CollectorSearchEventSink::default();
    let judged = Judged::new(&q);
    let (tx, rx) = sync_channel(4);
    let batch = GroundBatch {
        roots: vec![
            GroundRootSeen {
                path: "/w/report-mine".to_string(),
                id: 1,
                entry: Some(CoveredEntry {
                    is_directory: true,
                    ..covered_file("/w/report-mine")
                }),
            },
            GroundRootSeen {
                path: "/w/report-theirs".to_string(),
                id: 2,
                entry: Some(CoveredEntry {
                    is_directory: true,
                    ..covered_file("/w/report-theirs")
                }),
            },
        ],
        ..GroundBatch::default()
    };
    tx.send((0, News::Batch(Arc::new(batch)))).expect("send");
    tx.send(found(vec![
        covered_file("/w/report-mine/report.pdf"),
        covered_file("/w/report-mine-too/report.pdf"),
        covered_file("/w/report-theirs/report.pdf"),
    ]))
    .expect("send");
    tx.send(ended(GroundOutcome {
        failed_roots: vec!["/w/report-theirs".to_string()],
        ..to_the_end()
    }))
    .expect("send");
    let mine = [Reading {
        roots: Folders::of(&["/w/report-mine".to_string()]),
        ..Reading::default()
    }];

    let mut stream = ResultStream::new(&run, &sink, &q);
    let read = follow(&rx, &mine, &judged.judge(), &mut stream);
    stream.finish(CoverageFacts::new(
        read.ending,
        CoverageKind::Live,
        run.volume_id.clone(),
    ));

    let paths: Vec<String> = sink.rows().into_iter().map(|row| row.path).collect();
    assert_eq!(paths, ["/w/report-mine", "/w/report-mine/report.pdf"]);
    assert!(
        read.failed_roots.is_empty(),
        "a folder of somebody else's: {:?}",
        read.failed_roots
    );
}

#[test]
fn what_the_index_answered_for_is_not_reported_again() {
    // Counted either, which a run past its cap, or one that only counts, couldn't tell from its own rows.
    let run = run_for_test(&test_volume_id("answered"));
    let q = SearchQuery {
        count_only: true,
        skip_index: false,
        ..query("report")
    };
    let sink = CollectorSearchEventSink::default();
    let mut judged = Judged::new(&q);
    judged.answered = HashSet::from([hash_path("/w/report-1.pdf")]);
    let mut stream = ResultStream::new(&run, &sink, &q);
    let (_, News::Batch(batch)) = found(vec![covered_file("/w/report-1.pdf"), covered_file("/w/report-2.pdf")]) else {
        panic!("a batch");
    };
    judged
        .judge()
        .consume(&batch, &Folders::of(&["/".to_string()]), &mut stream);
    assert_eq!(stream.match_count(), 1);
}

// ── Batching ─────────────────────────────────────────────────────────

#[test]
fn rows_go_out_in_batches_of_at_most_a_hundred() {
    let run = run_for_test(&test_volume_id("batching"));
    let q = SearchQuery {
        limit: 1000,
        ..query("f")
    };
    let driven = drive(&run, &q, Vec::new(), 0, |tx| {
        let batch: Vec<CoveredEntry> = (0..250).map(|i| covered_file(&format!("/w/f{i:04}.txt"))).collect();
        tx.send(found(batch)).expect("send");
        tx.send(ended(to_the_end())).expect("send");
    });

    assert_eq!(driven.sink.rows().len(), 250);
    let sizes: Vec<usize> = driven.sink.batch_sizes().into_iter().filter(|size| *size > 0).collect();
    assert_eq!(
        sizes,
        vec![100, 100, 50],
        "full batches while they fill, then the remainder — not 250 events of one row"
    );
}

#[test]
fn the_index_half_goes_out_in_batches_too() {
    // Same rule on the other half: an arena that answered with 250 rows sends
    // three events, not 250. The frontend appends per event, so a row-per-event
    // stream is 250 renders of a growing list.
    let run = run_for_test(&test_volume_id("indexed-batching"));
    let q = SearchQuery {
        limit: 1000,
        ..query("f")
    };
    let sink = CollectorSearchEventSink::default();
    let mut stream = ResultStream::new(&run, &sink, &q);

    let rows: Vec<SearchResultEntry> = (0..250)
        .map(|i| indexed_row(&format!("/covered/f{i:04}.txt")))
        .collect();
    stream.add_indexed(rows, 250, HiddenMatches::default());

    let sizes: Vec<usize> = sink.batch_sizes().into_iter().filter(|size| *size > 0).collect();
    assert_eq!(sizes, vec![100, 100, 50]);
}

#[test]
fn a_lone_row_does_not_wait_for_company() {
    // A walk grinding through folders that match nothing must not hold the one
    // match it did find until the next batch happens to arrive — that's the 100 ms
    // half of "100 rows or 100 ms, whichever comes first".
    let run = run_for_test(&test_volume_id("interval"));
    let q = query("report");
    let started = Instant::now();
    let driven = drive(&run, &q, Vec::new(), 0, |tx| {
        tx.send(found(vec![covered_file("/w/report.pdf")])).expect("send");
        // Several flush intervals of silence, so both halves of the rule are
        // visible: the row went out during it, and progress kept arriving.
        // allowed-test-sleep: the silence IS the subject — a walk that says nothing for a while
        std::thread::sleep(Duration::from_millis(400));
        tx.send(ended(to_the_end())).expect("send");
    });

    let first_row_at = driven
        .sink
        .progress
        .lock_ignore_poison()
        .iter()
        .position(|event| !event.entries.is_empty())
        .expect("the row went out");
    assert!(first_row_at < driven.sink.batch_sizes().len() - 1, "before the end");
    assert!(
        started.elapsed() >= Duration::from_millis(400),
        "the walk really ran on"
    );
}

// ── The cap ──────────────────────────────────────────────────────────

#[test]
fn the_cap_stops_the_rows_and_never_the_walk() {
    // Convergence is the payoff: a walk stopped at the cap would leave the ground
    // it hadn't reached uncovered forever, and freeze "N so far" at a number that
    // never becomes true. So the rows stop, the count doesn't, and the walk runs
    // to the end.
    let run = run_for_test(&test_volume_id("capped"));
    let q = SearchQuery { limit: 2, ..query("f") };
    let driven = drive(&run, &q, Vec::new(), 0, |tx| {
        for i in 0..6 {
            tx.send(found(vec![covered_file(&format!("/w/f{i}.txt"))]))
                .expect("the walk is never turned away at the cap");
        }
        tx.send(ended(to_the_end())).expect("send");
    });

    assert_eq!(driven.ending, WalkEnding::Completed);
    assert_eq!(driven.sink.rows().len(), 2, "two rows, as asked");
    let complete = driven.sink.complete.lock_ignore_poison();
    assert_eq!(complete[0].match_count, 6, "and a count that kept rising past them");
    assert!(complete[0].coverage.capped);
}

#[test]
fn the_cap_covers_the_index_half_too() {
    // The engine truncates its own slice, so this guard never fires in
    // production — which is exactly why it's asserted here. `add_indexed` is what
    // the covered half arrives through, and a stream that trusted its caller's
    // length would emit past the cap the moment one changed.
    let run = run_for_test(&test_volume_id("indexed-cap"));
    let q = SearchQuery { limit: 2, ..query("f") };
    let sink = CollectorSearchEventSink::default();
    let mut stream = ResultStream::new(&run, &sink, &q);

    let rows: Vec<SearchResultEntry> = (0..5).map(|i| indexed_row(&format!("/covered/f{i}.txt"))).collect();
    stream.add_indexed(rows, 5, HiddenMatches::default());

    assert_eq!(sink.rows().len(), 2, "two rows, as asked");
    assert!(stream.capped());
    assert_eq!(
        sink.progress.lock_ignore_poison().last().expect("an event").match_count,
        5,
        "and the count is the volume's, not the slice's"
    );
}

#[test]
fn a_count_only_run_counts_without_building_a_single_row() {
    let run = run_for_test(&test_volume_id("count-only"));
    let q = SearchQuery {
        count_only: true,
        skip_index: false,
        ..query("f")
    };
    let driven = drive(&run, &q, Vec::new(), 0, |tx| {
        tx.send(found(vec![covered_file("/w/f1.txt"), covered_file("/w/f2.txt")]))
            .expect("send");
        tx.send(ended(to_the_end())).expect("send");
    });

    assert!(driven.sink.rows().is_empty());
    assert_eq!(driven.sink.complete.lock_ignore_poison()[0].match_count, 2);
}

// ── Progress ─────────────────────────────────────────────────────────

#[test]
fn progress_follows_the_walk_rather_than_the_batches_it_emits() {
    // The regression this guards: `dirs_found` and `current_path` used to be
    // derived from the batches the walk emitted, and a batch fills at 2 000
    // entries. So a walk grinding through a slow tree — or parked on a directory
    // that hangs — reported "0 folders scanned" and no path for as long as that
    // lasted, which reads as frozen. Here NOT ONE batch arrives, and the run still
    // reports where the walk is. No percentage and no ETA either way: the total is
    // unknown by definition (Decision 14).
    let run = run_for_test(&test_volume_id("progress"));
    let q = query("report");
    let sink = Arc::new(CollectorSearchEventSink::default());
    let judged = Judged::new(&q);
    let (tx, rx) = sync_channel(4);

    // Two reads, one joined and one of the run's own: their folders add up.
    let reads = reads(2);
    reads[0].dirs_scanned.store(40, Ordering::Relaxed);
    reads[1].dirs_scanned.store(1, Ordering::Relaxed);
    *reads[0].current_dir.lock_ignore_poison() = Some("/w/deep/slow".to_string());
    tx.send(ended(to_the_end())).expect("send");
    tx.send((1, News::Ended(to_the_end()))).expect("send");

    let mut stream = ResultStream::new(&run, sink.as_ref(), &q);
    follow(&rx, &reads, &judged.judge(), &mut stream);
    stream.finish(CoverageFacts::new(
        WalkEnding::Completed,
        CoverageKind::Live,
        run.volume_id.clone(),
    ));

    let progress = sink.progress.lock_ignore_poison();
    let last = progress.last().expect("at least one event");
    assert_eq!(last.dirs_found, 41, "the count comes off the walk, not the batches");
    assert_eq!(last.current_path.as_deref(), Some("/w/deep/slow"));
}

// ── Terminal states ──────────────────────────────────────────────────

#[test]
fn a_completed_walk_that_covered_its_ground_reads_as_complete() {
    let run = run_for_test(&test_volume_id("complete"));
    let q = query("report");
    let driven = drive(&run, &q, Vec::new(), 0, |tx| {
        tx.send(ended(to_the_end())).expect("send");
    });
    assert_eq!(driven.ending, WalkEnding::Completed);
    assert_eq!(driven.sink.complete.lock_ignore_poison().len(), 1);
    assert!(driven.sink.cancelled.lock_ignore_poison().is_empty());
}

#[test]
fn cancelling_stops_the_run_promptly_and_ends_it_as_cancelled() {
    // Escape, or the dialog closing. The run must not wait for a walk that may be
    // parked on a slow network read, so the wait is bounded by the flush interval.
    let run = run_for_test(&test_volume_id("cancel"));
    let q = query("report");
    let sink = Arc::new(CollectorSearchEventSink::default());
    let judged = Judged::new(&q);
    // A walk that says nothing for a long time (a network read in flight): only
    // the cancel gets this run out, so the sender is deliberately never joined.
    let (tx, rx) = sync_channel::<GroundNews>(1);
    std::thread::spawn(move || {
        // allowed-test-sleep: fake latency — a walk parked on a slow read, which only the cancel gets out of
        std::thread::sleep(Duration::from_secs(5));
        let _ = tx.send(ended(to_the_end()));
    });
    let cancel_at = run.cancel_token();
    std::thread::spawn(move || {
        // allowed-test-sleep: the canceller's head start, so the pump is waiting when it fires
        std::thread::sleep(Duration::from_millis(20));
        cancel_at.cancel();
    });

    let started = Instant::now();
    let mut stream = ResultStream::new(&run, sink.as_ref(), &q);
    let ending = follow(&rx, &reads(1), &judged.judge(), &mut stream).ending;
    let elapsed = started.elapsed();
    stream.finish(CoverageFacts::new(ending, CoverageKind::Live, run.volume_id.clone()));

    assert_eq!(ending, WalkEnding::Cancelled);
    assert!(
        elapsed < Duration::from_millis(500),
        "it stopped without waiting the walk out ({elapsed:?})"
    );
    let cancelled = sink.cancelled.lock_ignore_poison();
    assert_eq!(cancelled.len(), 1, "one terminal event, and it's the cancelled one");
    assert_eq!(cancelled[0].coverage.walk, WalkEnding::Cancelled);
    assert!(sink.complete.lock_ignore_poison().is_empty());
}

#[test]
fn a_walk_that_stopped_without_being_asked_reads_as_interrupted() {
    // The drive went away mid-walk. `GroundOutcome::finished` says the read
    // stopped early; that we did NOT ask is what makes it a disconnect rather than
    // a cancel, and the two are different sentences in the UI.
    let run = run_for_test(&test_volume_id("disconnect"));
    let q = query("report");
    let driven = drive(&run, &q, Vec::new(), 0, |tx| {
        tx.send(found(vec![covered_file("/w/report.pdf")])).expect("send");
        tx.send(ended(GroundOutcome::default())).expect("send");
    });

    assert_eq!(driven.ending, WalkEnding::Interrupted);
    let complete = driven.sink.complete.lock_ignore_poison();
    assert_eq!(complete[0].coverage.walk, WalkEnding::Interrupted);
    assert_eq!(complete[0].match_count, 1, "what it did find is still real");
}

#[test]
fn a_walk_that_finished_having_given_up_on_ground_says_so_on_its_own_field() {
    // The quiet third way a run comes back short (Accepted difference 9). The
    // walk covered every root it took and nobody stopped it, so `walk` reads
    // `completed` — and the list is still a lower bound. Folding this into
    // `interrupted` would tell the user the drive went away, which isn't what
    // happened: those directories stay unlisted and the next search retries them.
    let run = run_for_test(&test_volume_id("gave-up"));
    let q = query("report");
    let driven = drive(&run, &q, Vec::new(), 0, |tx| {
        tx.send(found(vec![covered_file("/w/report.pdf")])).expect("send");
        tx.send(ended(to_the_end_but_gave_up())).expect("send");
    });

    assert_eq!(driven.ending, WalkEnding::Completed, "it did reach the end");
    assert!(driven.abandoned_ground, "and it read less than the tree holds");
    let complete = driven.sink.complete.lock_ignore_poison();
    assert!(
        complete[0].coverage.abandoned_ground,
        "the terminal event has to carry it, or the UI can't label the list short"
    );
}

#[test]
fn one_read_cut_short_makes_the_whole_run_short() {
    // Two reads followed, and one lost its ground. The other finishing doesn't get to make the list
    // look complete, whichever ends first.
    for cut_short in [0, 1] {
        let run = run_for_test(&test_volume_id("partial"));
        let q = query("report");
        let sink = CollectorSearchEventSink::default();
        let judged = Judged::new(&q);
        let (tx, rx) = sync_channel(4);
        for read in 0..2 {
            let outcome = GroundOutcome {
                finished: read != cut_short,
                ..GroundOutcome::default()
            };
            tx.send((read, News::Ended(outcome))).expect("send");
        }
        let mut stream = ResultStream::new(&run, &sink, &q);
        let ending = follow(&rx, &reads(2), &judged.judge(), &mut stream).ending;
        assert_eq!(ending, WalkEnding::Interrupted, "read {cut_short}");
    }
}

#[test]
fn a_walk_that_never_reported_at_all_reads_as_interrupted() {
    // The reader thread died, or the process is coming down. Nothing may claim the
    // frontier was covered.
    let run = run_for_test(&test_volume_id("silent"));
    let q = query("report");
    let driven = drive(&run, &q, Vec::new(), 0, |_tx| {});
    assert_eq!(driven.ending, WalkEnding::Interrupted);
}

#[test]
fn our_own_cancel_comes_ahead_of_what_the_reads_say() {
    // They stopped because we did, so the order IS the difference between "you stopped it" and "the drive
    // went away".
    let run = run_for_test(&test_volume_id("cancelled-first"));
    let q = query("report");
    let sink = CollectorSearchEventSink::default();
    let judged = Judged::new(&q);
    let (tx, rx) = sync_channel(4);
    tx.send(ended(GroundOutcome::default())).expect("send");
    run.cancel_token().cancel();
    let mut stream = ResultStream::new(&run, &sink, &q);
    let ending = follow(&rx, &reads(1), &judged.judge(), &mut stream).ending;
    assert_eq!(ending, WalkEnding::Cancelled);
}

/// Regression: a root the volume answered "no" about is not a drive that went
/// away. Counted as unreached, the one NAS folder whose name didn't match made
/// the dialog say the drive had gone, over a share that was fine.
#[test]
fn a_failed_root_completes_the_walk_and_is_named() {
    let run = run_for_test(&test_volume_id("failed-root"));
    let q = query("report");
    let sink = CollectorSearchEventSink::default();
    let judged = Judged::new(&q);
    let folder = "/Volumes/testshare/documents/Testföretag AB".to_string();
    let (tx, rx) = sync_channel(4);
    tx.send(ended(GroundOutcome {
        failed_roots: vec![folder.clone()],
        ..to_the_end()
    }))
    .expect("send");
    let wanted = [Reading {
        roots: Folders::of(std::slice::from_ref(&folder)),
        ..Reading::default()
    }];
    let mut stream = ResultStream::new(&run, &sink, &q);
    let read = follow(&rx, &wanted, &judged.judge(), &mut stream);
    assert_eq!(read.ending, WalkEnding::Completed);
    assert_eq!(read.failed_roots, [folder]);
}

#[test]
fn a_stopped_run_stops_counting_as_well_as_showing() {
    // Cancel's end state is "what was found before stopping", so the gate has to
    // cover the COUNT, not just the rows: a walk winding down still hands over
    // whatever batch it was mid-way through, and counting those would leave the
    // number on screen creeping up after the user pressed Escape.
    let run = run_for_test(&test_volume_id("stopped"));
    run.cancel_token().cancel();
    let q = query("report");
    let sink = CollectorSearchEventSink::default();
    let judged = Judged::new(&q);
    let mut stream = ResultStream::new(&run, &sink, &q);

    let (_, News::Batch(batch)) = found(vec![covered_file("/walked/report.pdf")]) else {
        panic!("a batch");
    };
    judged
        .judge()
        .consume(&batch, &Folders::of(&["/".to_string()]), &mut stream);

    assert_eq!(
        stream.match_count(),
        0,
        "a match found after the stop is not this run's"
    );
    assert!(sink.rows().is_empty());
    // Progress still moves: what the walk READ is true whoever asked for it, and
    // the terminal event reports it.
    assert_eq!(stream.dirs_found(), 0);
}

// ── The wire ─────────────────────────────────────────────────────────

#[test]
fn the_event_family_keeps_its_wire_names() {
    // The frontend listens by string, and a window's capability permission is
    // granted under that string, so a rename is a listener that silently never
    // fires. `#[tauri_specta(event_name = …)]` pins each one; this is what says so
    // out loud, on the side that emits them.
    use tauri_specta::Event;

    assert_eq!(events::SearchProgressEvent::NAME, "search-progress");
    assert_eq!(events::SearchCompleteEvent::NAME, "search-complete");
    assert_eq!(events::SearchCancelledEvent::NAME, "search-cancelled");
    assert_eq!(events::SearchErrorEvent::NAME, "search-error");
}

// ── Finder tags ──────────────────────────────────────────────────────

#[test]
fn a_walked_entry_is_judged_by_its_tags_and_shown_with_them() {
    use crate::search::disk_tags::testing::tag;
    tag("/walked-tags/red.pdf", "Red");
    tag("/walked-tags/blue.pdf", "Blue");
    tag("/walked-tags/skipped/red.pdf", "Red");
    let feed = |tx: &SyncSender<GroundNews>| {
        let files = [
            "red.pdf",
            "blue.pdf",
            "plain.pdf",
            "skipped/red.pdf",
            "skipped/plain.pdf",
        ];
        let files = files.map(|file| covered_file(&format!("/walked-tags/{file}")));
        tx.send(found(files.into())).expect("send");
        tx.send(ended(to_the_end())).expect("send");
    };
    let shown = |driven: &Driven| -> Vec<(String, Vec<String>)> {
        let rows = driven.sink.rows().into_iter();
        rows.map(|row| (row.name, row.tags.into_iter().map(|tag| tag.name).collect()))
            .collect()
    };

    let asking = SearchQuery {
        name_pattern: None,
        tags: vec!["red".to_string()],
        exclude_dir_names: Some(vec!["skipped".to_string()]),
        ..query("")
    };
    let driven = drive(&run_for_test(&test_volume_id("tags")), &asking, Vec::new(), 0, feed);
    assert_eq!(shown(&driven), [("red.pdf".to_string(), vec!["Red".to_string()])]);
    let hidden = driven.sink.complete.lock_ignore_poison()[0].coverage.hidden_by_excludes;
    assert_eq!(hidden, 1, "the tagged one alone: the other isn't a match");

    // Asked without tags, a row still shows its own.
    let driven = drive(
        &run_for_test(&test_volume_id("dots")),
        &query("blue"),
        Vec::new(),
        0,
        feed,
    );
    assert_eq!(shown(&driven), [("blue.pdf".to_string(), vec!["Blue".to_string()])]);
}
