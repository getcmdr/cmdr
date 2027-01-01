//! A live search: what the index and memory hold, then the reads.
//!
//! One run, three shapes of caller. [`start_live`] hands the dialog a run id and
//! reports over events; [`run_live_collected`] folds the same run into one reply
//! for a transport that can't carry them (`live/collect.rs`); both drive
//! [`run_live_blocking`], which IS the run.
//!
//! The order inside it is the whole design. Ask the coverage question, load the
//! arena the answer is honored against, find or start a read for each folder the
//! index doesn't cover (`search/ground.rs`), answer from the index and from what
//! those reads have found, and only then take their news. A read is joined before
//! it's looked at, so nothing falls between the two. The coverage model itself is
//! `coverage.rs`; the first half is the same answer a plain `run_blocking` gives.

use cmdr_fs::volume::VolumeId;
use std::collections::HashSet;

use super::coverage::{
    CoverageQuestion, arena_for_coverage, coverage_kind, coverage_of, coverage_scopes, coverage_without_index,
};
use super::{ScopeError, Target, host_context, resolve_target, target_on};
use crate::search::NameRules;
use crate::search::disk_tags;
use crate::search::excludes::ExcludeRules;
use crate::search::ground::{self, Folders, Plan};
use crate::search::index_source::scope_pairs;
use crate::search::live::{
    self, CollectingSink, CoverageFacts, CoverageKind, LiveAnswer, LiveRun, Reading, ResultStream, RunOrigin, RunSink,
    SearchPhase, SearchRunError, UnresolvedScope, WalkEnding, WalkJudge,
};
use crate::search::matcher::{AskedTags, CompiledQuery, Evaluator};
use crate::search::query::to_index_relative;
use crate::search::seam::{CoveredHalf, SearchError};
use crate::search::types::{SearchQuery, TagCoverage};
use crate::search::volumes::{self, VolumeLoad};

/// What starting a live search hands back before any of it has happened.
#[derive(Debug, Clone, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LiveSearchStart {
    /// Echoed from the request. Every event this run emits carries it.
    pub run_id: String,
    /// The ONE volume routing picked, known before the search has read anything,
    /// so the UI can name the drive it's about to search.
    pub target_volume_id: VolumeId,
}

/// Start a live search: register the run, and drive it on a thread of its own.
///
/// Returns as soon as routing has picked a volume, which is the only part that
/// can fail fast. Everything after that — a multi-second arena load, a walk that
/// may run for minutes — reports over events, because an IPC command may not sit
/// on the handler thread while it happens (`commands/CLAUDE.md`).
///
/// Starting a run SUPERSEDES every other one: the dialog asks one question at a
/// time. ❌ That is not a cancel — their reads keep going (Decision 11).
pub(crate) fn start_live(
    app: tauri::AppHandle,
    query: SearchQuery,
    run_id: String,
    order: u64,
) -> Result<LiveSearchStart, String> {
    volumes::touch_activity();
    volumes::cancel_idle_timer();

    let target = resolve_target(&query).map_err(|e| e.to_string())?;
    let started = LiveSearchStart {
        run_id: run_id.clone(),
        target_volume_id: target.volume_id.clone(),
    };
    let run = live::register(&run_id, &target.volume_id, RunOrigin::Dialog { order });

    let spawned = std::thread::Builder::new().name("search-live".into()).spawn(move || {
        let sink = live::TauriSearchEventSink::new(app);
        run_live_blocking(query, target, &run, &sink);
        live::deregister(&run.run_id);
    });
    if let Err(e) = spawned {
        live::deregister(&run_id);
        return Err(format!("Search couldn't start: {e}"));
    }
    Ok(started)
}

/// Why an agent's search couldn't start, typed so a caller branches on the variant, never on the
/// words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CollectedSearchError {
    /// The scope's include paths live on more than one volume.
    ScopeSpansVolumes(ScopeError),
    /// The run's thread wouldn't spawn. The message is the whole sentence.
    CouldntStart(String),
}

/// Run a live search for a caller that can't subscribe to its events, and hand
/// back one answer.
///
/// The same run [`start_live`] starts: the same coverage question, the same
/// arena, the same walk, the same matching. Only the reporting differs, because
/// an MCP tool call is one request and one reply (`live/collect.rs` says what
/// survives the flattening).
///
/// Blocks for up to `budget` — call it inside `spawn_blocking`. ❌ Returning
/// does not stop the read: what it finds is kept for a while (`search/ground.rs`),
/// so the same search run again continues from where this one left off.
///
/// `on_volume` is the index the caller already placed the query on, which
/// skips the scope routing (`target_on`); `None` routes by the scope as the
/// dialog does.
pub(crate) fn run_live_collected(
    query: SearchQuery,
    on_volume: Option<&VolumeId>,
    budget: std::time::Duration,
) -> Result<LiveAnswer, CollectedSearchError> {
    collected(query, on_volume, budget, run_live_blocking)
}

/// `body`'s run, registered as an agent's and folded into the one answer `budget` leaves time for.
pub(super) fn collected(
    query: SearchQuery,
    on_volume: Option<&VolumeId>,
    budget: std::time::Duration,
    body: impl FnOnce(SearchQuery, Target, &LiveRun, &dyn RunSink) + Send + 'static,
) -> Result<LiveAnswer, CollectedSearchError> {
    // An agent has no dialog to close, so the call itself stands in for one: the
    // arena drops 30 s after its answer (the 10-minute backstop stays underneath), and
    // not while this call or another agent's still waits on one.
    let _in_flight = volumes::agent_search_started();
    volumes::touch_activity();

    let target = match on_volume {
        Some(volume_id) => target_on(&query, volume_id),
        None => resolve_target(&query).map_err(CollectedSearchError::ScopeSpansVolumes)?,
    };
    let volume_id = target.volume_id.clone();
    let run_id = format!("agent-{}", uuid::Uuid::new_v4());
    let run = live::register(&run_id, &volume_id, RunOrigin::Agent);

    let sink = std::sync::Arc::new(CollectingSink::default());
    let run_sink = std::sync::Arc::clone(&sink);
    let spawned = std::thread::Builder::new().name("search-agent".into()).spawn(move || {
        body(query, target, &run, run_sink.as_ref());
        live::deregister(&run.run_id);
    });
    if let Err(e) = spawned {
        live::deregister(&run_id);
        return Err(CollectedSearchError::CouldntStart(format!(
            "Search couldn't start: {e}"
        )));
    }

    Ok(sink.answer_within(budget, volume_id))
}

/// A live search, start to terminal event. Long-lived and synchronous; call it
/// on a thread of its own.
pub(super) fn run_live_blocking(query: SearchQuery, target: Target, run: &LiveRun, sink: &dyn RunSink) {
    let mut stream = ResultStream::new(run, sink, &query);
    stream.announce(SearchPhase::ResolvingCoverage);

    // A volume no drive index can serve (a server) is neither asked nor walked. The
    // scope comes back as not covered, the same gap the index-only answer reports.
    if !target.can_be_indexed {
        stream.finish(CoverageFacts {
            uncovered_scopes: target.include_paths.clone(),
            ..CoverageFacts::new(WalkEnding::NothingToWalk, CoverageKind::Live, target.volume_id.clone())
        });
        return;
    }

    let scopes = coverage_scopes(&target);
    let Groundwork {
        question,
        mut plan,
        half,
        answered,
        mount_root,
        tag_coverage,
    } = match groundwork(&query, &target, &scopes, run) {
        Ok(ground) => ground,
        Err((error, message)) => {
            stream.fail(error, message);
            return;
        }
    };

    let mut unresolved_scopes = Vec::new();
    if let Some(half) = half {
        unresolved_scopes = half.unresolved_scopes;
        stream.add_indexed(half.entries, half.total, half.hidden);
    }

    // What every ending reports is built by the crate's one report from these facts
    // (`cmdr_search::run::CoverageFacts`).
    let unresolved_scopes = unresolved_with_walk(unresolved_scopes, &target, &scopes, &plan.unanswered);
    let mut unreadable = question.unreadable;
    ground::add_unread(&mut unreadable, plan.unread());
    let kind = coverage_kind(&plan.unanswered, &scopes);
    let has_tags = disk_tags::has_tags_on_disk(&target.volume_id);
    let tag_coverage = disk_tags::in_scope(tag_coverage, kind, has_tags);
    let facts = |walk: WalkEnding| CoverageFacts {
        unresolved_scopes: unresolved_scopes.clone(),
        tag_coverage,
        ..CoverageFacts::new(walk, kind, target.volume_id.clone())
    };

    // Nothing left to read, or nobody left waiting for it, or a volume that wouldn't
    // be read. `finish` relabels the ending when the run was stopped.
    let news = plan.take_news().filter(|_| !plan.followed.is_empty());
    let Some(news) = news else {
        let walk = if plan.refused {
            // The answer is a lower bound, and says so.
            WalkEnding::Interrupted
        } else {
            WalkEnding::NothingToWalk
        };
        unreadable.settle();
        stream.finish(CoverageFacts {
            unreadable,
            ..facts(walk)
        });
        return;
    };
    let home_dir = crate::search::host_home_dir();
    let compiled = match CompiledQuery::compile(&query, Evaluator::LiveWalk, &NameRules::host(), home_dir.as_deref()) {
        Ok(compiled) => compiled,
        Err(e) => {
            stream.fail(SearchRunError::Query, e.to_string());
            return;
        }
    };
    let excludes = match ExcludeRules::from_query(&query, compiled.case_insensitive(), NameRules::host().fold) {
        Ok(excludes) => excludes,
        Err(e) => {
            stream.fail(SearchRunError::Query, e.to_string());
            return;
        }
    };
    let passed_over = Folders::of(&plan.passed_over);
    let asked_tags = AskedTags::of(&query);
    let read_tags = |path: &str| {
        if has_tags { disk_tags::read(path) } else { Vec::new() }
    };
    let judge = WalkJudge {
        compiled: &compiled,
        excludes: &excludes,
        volume_root: mount_root.as_deref(),
        home_dir: home_dir.as_deref(),
        answered: &answered,
        passed_over: &passed_over,
        asked_tags: asked_tags.as_ref(),
        read_tags: &read_tags,
    };
    let reads: Vec<Reading> = plan
        .followed
        .iter()
        .map(|followed| {
            let (dirs_scanned, current_dir) = followed.ground.pulse();
            Reading {
                roots: Folders::of(&followed.roots),
                dirs_scanned,
                current_dir,
            }
        })
        .collect();
    let read = live::follow(&news, &reads, &judge, &mut stream);

    // What the reads were refused is known only now: a folder says no once somebody
    // has tried, so an answer from before would be silent on exactly the case the
    // user can act on (no Full Disk Access).
    for (followed, reading) in plan.followed.iter().zip(&reads) {
        ground::add_unread(&mut unreadable, followed.ground.unread_under(&reading.roots));
    }
    unreadable.settle();
    // One read can be under way while another wasn't allowed to start, and nothing speaks for its folders.
    let ending = match read.ending {
        WalkEnding::Completed if plan.refused => WalkEnding::Interrupted,
        ending => ending,
    };
    stream.finish(CoverageFacts {
        unreadable,
        walk_abandoned_ground: read.abandoned_ground,
        failed_roots: read.failed_roots,
        ..facts(ending)
    });
}

/// The index's unresolved scopes, each marked with whether this run's walk took
/// it as a frontier root, in the canonical form both halves speak.
///
/// Paired against `scopes` (the query's include paths canonicalized once, in
/// order, by `coverage_scopes`) rather than canonicalized again: a second
/// `realpath` at the end of a run would cost a stalled mount its deadline over a
/// scope the run already named.
fn unresolved_with_walk(
    unresolved: Vec<String>,
    target: &Target,
    scopes: &[String],
    frontier: &[String],
) -> Vec<UnresolvedScope> {
    let read = Folders::of(frontier);
    let canonical_of = |path: &str| {
        target
            .include_paths
            .iter()
            .position(|include| include == path)
            .and_then(|i| scopes.get(i).cloned())
            .unwrap_or_else(|| target.canonical_scope(path))
    };
    unresolved
        .into_iter()
        .map(|path| {
            let canonical = canonical_of(&path);
            UnresolvedScope {
                walked: scopes.contains(&canonical) && read.hold(&canonical),
                path,
            }
        })
        .collect()
}

/// Everything a live run works out before it emits anything.
struct Groundwork {
    /// What the index can't answer for, and which state of it that describes.
    question: CoverageQuestion,
    /// Where each of those folders is answered from, reads under way included.
    plan: Plan,
    /// What the index and memory answer, ready to emit. `None` when neither has any
    /// of the scope, or when the run was stopped before the arena landed.
    half: Option<CoveredHalf>,
    /// What of it the reads will find again ([`ground::answer`]).
    answered: HashSet<u64>,
    /// Where the volume is mounted, for the judging of a found entry's path.
    mount_root: Option<String>,
    /// Whether the drive's Finder tags could answer the query's, asked before the index was.
    tag_coverage: TagCoverage,
}

/// Ask the coverage question, load the arena the answer is honored against
/// (Decision 12: in that order, so the arena holds every row the answer calls
/// covered), see to the rest, and answer with what there is.
///
/// A run somebody stopped while that arena was loading does none of it: the wait is
/// seconds on a big drive, and a scan nobody will see is the cheapest work there is
/// to not do.
fn groundwork(
    query: &SearchQuery,
    target: &Target,
    scopes: &[String],
    run: &LiveRun,
) -> Result<Groundwork, (SearchRunError, String)> {
    let volume_id = &target.volume_id;
    let (question, load) = if query.skip_index {
        log::info!("Live search: leaving the index of '{volume_id}' out, as asked");
        // Rows an earlier search read can be as old as the index's, and it's the disk that's asked now.
        ground::forget_the_finished_of(volume_id);
        (coverage_without_index(volume_id, scopes), VolumeLoad::NotIndexed)
    } else {
        let question = coverage_of(volume_id, scopes);
        let load = arena_for_coverage(volume_id, target.from_scope, &question);
        (question, load)
    };
    let loaded = match load {
        VolumeLoad::Loaded(loaded) => Some(loaded),
        // Not an error and not a gap: nothing is covered, so the frontier (the
        // scope itself) is the whole answer, and it gets read.
        VolumeLoad::NotIndexed => None,
        VolumeLoad::Failed(e) => {
            log::warn!("Live search: volume '{volume_id}' isn't searchable: {e}");
            return Err((SearchRunError::IndexUnreadable, INDEX_UNREADABLE.to_string()));
        }
    };
    let mount_root = volumes::mount_root_of(volume_id, loaded.as_deref());
    let tag_coverage = disk_tags::coverage(query, volume_id, loaded.as_deref());
    if run.is_cancelled() {
        return Ok(Groundwork {
            plan: Plan::default(),
            half: None,
            answered: HashSet::new(),
            mount_root,
            tag_coverage,
            question,
        });
    }

    let plan = plan_for(query, volume_id, &question.frontier, mount_root.clone(), |path| {
        loaded.as_deref().is_some_and(|loaded| {
            to_index_relative(path, loaded.mount_root.as_deref())
                .is_some_and(|path| ground::has_row(&loaded.index, &path))
        })
    })?;
    let weights = volumes::weights_for(volume_id);
    let home_dir = crate::search::host_home_dir();
    let scope = scope_pairs(&target.include_paths, home_dir.as_deref(), target.namespace);
    let answer = ground::answer(
        query,
        &scope,
        loaded.as_deref(),
        &plan,
        &host_context(&weights, home_dir.as_deref()),
    )
    .map_err(|error| refused_by(error, volume_id))?;
    if !query.skip_index && !question.frontier.is_empty() {
        // The index can list these folders from here on, and the arena won't know.
        volumes::mark_shown_beyond(volume_id, &question.frontier);
    }

    Ok(Groundwork {
        question,
        plan,
        half: answer.half,
        answered: answer.answered,
        mount_root,
        tag_coverage,
    })
}

/// Where the uncovered folders are answered from, with a read under way for each one
/// memory doesn't hold.
///
/// A read refuses a query that narrows nothing, whatever the arena would have
/// allowed: the arena's cost is knowable and a filesystem's isn't (`matcher.rs`).
/// Refusing the RUN rather than answering from the index alone is the honest half —
/// a confident-looking list that silently skipped the unindexed ground is what this
/// effort exists to remove. So a query no read may take runs only where memory has
/// everything.
fn plan_for(
    query: &SearchQuery,
    volume_id: &VolumeId,
    frontier: &[String],
    mount_root: Option<String>,
    is_known: impl Fn(&str) -> bool,
) -> Result<Plan, (SearchRunError, String)> {
    if frontier.is_empty() {
        return Ok(Plan::default());
    }
    // Whether it narrows, and nothing else, so home has no say.
    match CompiledQuery::compile(query, Evaluator::LiveWalk, &NameRules::host(), None) {
        Ok(_) => Ok(ground::with_reads(volume_id, mount_root, frontier, is_known)),
        Err(e) => {
            let plan = ground::from_memory(volume_id, frontier);
            if plan.unanswered.is_empty() {
                Ok(plan)
            } else {
                Err((SearchRunError::Query, e.to_string()))
            }
        }
    }
}

/// What a run says when the index won't open or a read from it fails.
pub(super) const INDEX_UNREADABLE: &str = "Cmdr can’t read this drive’s index. Re-indexing the drive fixes it.";

/// Why the first half has no answer, classified the way the run's error event reports
/// it. A query the engine refuses is the user's to fix; a read the index couldn't make
/// is the drive's, said in the words a person can act on, with the detail in the log.
pub(super) fn refused_by(error: SearchError, volume_id: &VolumeId) -> (SearchRunError, String) {
    match error {
        SearchError::Query(error) => (SearchRunError::Query, error.to_string()),
        SearchError::SourceUnreadable(error) => {
            log::warn!("Live search: volume '{volume_id}': {error}");
            (SearchRunError::IndexUnreadable, INDEX_UNREADABLE.to_string())
        }
    }
}
