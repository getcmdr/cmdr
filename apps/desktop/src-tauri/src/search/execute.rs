//! Single-volume search orchestration.
//!
//! A search covers at most ONE volume: the volume its scope points at, or the boot
//! volume when it has no scope. This module resolves that target, loads its arena,
//! runs the pure engine over it, and hands back its ranked results. It's the one place
//! both the search dialog (`commands/search.rs`) and the MCP `search`/`ai_search`
//! tools funnel through, so routing and the honesty signal live once.
//!
//! The ceiling is enforced HERE, not in the dialog: [`resolve_target`] returns one
//! target or refuses. A scope spanning two volumes has no honest answer, so it's an
//! error rather than a quiet pick. Why one volume at all: `docs/specs/unindexed-search-plan.md`
//! Decision 4 — a fan-out is the only way a search can silently omit a drive.
//!
//! ## Two ways to run one
//!
//! - [`run_blocking`] answers from the index, and from folders an earlier search
//!   read (`ground.rs`), and returns. Everything it knows, it knows already; a scope
//!   neither has comes back as an honest gap. It lives here, with the routing.
//! - [`start_live`] gives the same answer AND reads what neither can answer for,
//!   reporting over events until it's done. The run itself is `live_run.rs`, over
//!   the coverage model in `coverage.rs`.
//!
//! [`run_live_collected`] is the second of those over a transport that can't
//! carry events: same run, same walk, folded into one reply
//! (`live/collect.rs`). The MCP tools take it, which is all Decision 10's "a
//! thin wrapper on the same path" amounts to in code.
//!
//! The two halves of a live run are complementary: the frontier (`Index::coverage`)
//! is the ground the index has nothing to say about, so the engine's unfiltered pass
//! over the scope IS the covered half, and nothing enumerates covered subtrees. The
//! index can still hold rows in there, from a walk that was cut short. `ground::answer`
//! settles which half reports those.

use crate::index_host::index;
use cmdr_fs::volume::{VolumeId, root_volume_id, root_volume_id_ref};

use super::NameRules;
use super::context::SearchContext;
use super::disk_tags;
use super::ground::{self, Plan};
use super::index_source::{IndexSource, scope_pairs};
use super::ranking::ImportanceWeights;
use super::seam::{CoveredHalf, SearchError, search_covered};
use super::types::{SearchQuery, SearchResult, TagCoverage};
use super::volumes::{self, LoadedVolume, VolumeLoad};

mod coverage;
mod granted_run;
mod live_run;

pub(crate) use granted_run::run_granted_collected;
pub(crate) use live_run::{CollectedSearchError, LiveSearchStart, run_live_collected, start_live};

/// The one volume a search targets: the volume id plus the scope include paths that
/// belong to it (empty for a whole-volume search). `from_scope` marks a target the
/// user explicitly scoped to, so an unindexed one becomes an honest coverage gap
/// rather than a silent skip, and an arena behind its index catches up first unless
/// the scope is the volume's own root.
#[cfg_attr(test, derive(Debug))]
struct Target {
    volume_id: VolumeId,
    include_paths: Vec<String>,
    from_scope: bool,
    /// Whether any drive index can serve this volume (`BackendKind::can_be_indexed`).
    /// A server's can't, so a live run answers "not covered" without walking it: a
    /// walk stands an index up for the volume it walks.
    can_be_indexed: bool,
    /// Whose names the scope paths are in, decided once from the volume, so every
    /// place that canonicalizes a scope agrees: the coverage question, the index
    /// lookup, and the walk's frontier are matched by string.
    namespace: crate::search::index_source::PathNamespace,
}

impl Target {
    /// One scope path the way the index and the walk will name it.
    fn canonical_scope(&self, path: &str) -> String {
        super::index_source::canonicalize_scope_path(path, self.namespace)
    }
}

/// Why a query's scope can't be reduced to the one volume a search may cover. Typed
/// so callers branch on the variant, never on the message.
///
/// The `Display` text is the sentence the dialog toasts and MCP returns. Draft copy pending
/// David's review; it lives in Rust because this IPC boundary carries a bare message (see
/// `query-runner.svelte.ts`'s `describeRunFailure`), same as the engine's "Query too broad".
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ScopeError {
    /// The include paths live on more than one volume. Carries the volume ids in
    /// first-seen order.
    #[error("A search covers one volume at a time. Narrow the scope to a single volume, or search them one by one.")]
    SpansMultipleVolumes { volume_ids: Vec<VolumeId> },
}

/// Resolve a query's scope into the ONE volume to search.
///
/// - **Scoped** (`include_paths` non-empty): every path routes to its owning volume
///   (`volume_id_for_local_path`). They must agree, or there's nothing to search;
///   the target then carries all of them and is `from_scope`.
/// - **Unscoped**: the boot volume, whole-volume, not `from_scope` (nobody asked for
///   it, so an unindexed boot volume isn't a coverage gap to report).
fn resolve_target(query: &SearchQuery) -> Result<Target, ScopeError> {
    let Some(paths) = query.include_paths.as_ref().filter(|p| !p.is_empty()) else {
        return Ok(Target {
            volume_id: root_volume_id(),
            include_paths: Vec::new(),
            from_scope: false,
            can_be_indexed: true,
            namespace: crate::search::index_source::path_namespace(root_volume_id_ref()),
        });
    };

    let mut volume_ids: Vec<VolumeId> = Vec::new();
    for path in paths {
        let volume_id = index().volume_id_for_path(path);
        if !volume_ids.contains(&volume_id) {
            volume_ids.push(volume_id);
        }
    }
    if volume_ids.len() > 1 {
        return Err(ScopeError::SpansMultipleVolumes { volume_ids });
    }
    let volume_id = volume_ids.remove(0);
    Ok(Target {
        can_be_indexed: volume_can_be_indexed(&volume_id, &paths[0]),
        namespace: crate::search::index_source::path_namespace(&volume_id),
        volume_id,
        include_paths: one_of_each(paths),
        from_scope: true,
    })
}

/// The volume a [`run_live_collected`] of `query` covers, routed the way it routes; `None` for a
/// scope that spans volumes, which that run refuses.
pub(crate) fn volume_searched(query: &SearchQuery, on_volume: Option<&VolumeId>) -> Option<VolumeId> {
    match on_volume {
        Some(volume_id) => Some(volume_id.clone()),
        None => resolve_target(query).ok().map(|target| target.volume_id),
    }
}

/// The scope paths with each one kept once, in first-seen order.
///
/// Every coverage list a run reports (`uncovered_scopes`, `unresolved_scopes`) is built
/// from these, and the dialog keys each list by path: a scope naming one folder twice
/// threw Svelte's `each_key_duplicate` and closed Search (cmdr-reports#114). Walking
/// or asking about the same folder twice buys nothing anyway.
fn one_of_each(paths: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::with_capacity(paths.len());
    paths
        .iter()
        .filter(|path| seen.insert(path.as_str()))
        .cloned()
        .collect()
}

/// The target for a query its caller already placed on one volume's index
/// (`crates/cmdr-agent-tools/src/read/search/placement.rs`), so its paths aren't routed again.
///
/// The one case path routing can't express: a share that isn't connected. Its
/// locations sit under its last root (`/Volumes/testshare`), which routes to the boot
/// disk once nothing is mounted there, so only the caller's resolution reaches the
/// share's index on disk. Empty include paths are the whole volume, as unscoped is.
fn target_on(query: &SearchQuery, volume_id: &VolumeId) -> Target {
    let include_paths = query.include_paths.as_deref().map(one_of_each).unwrap_or_default();
    Target {
        can_be_indexed: volume_can_be_indexed(volume_id, include_paths.first().map_or("", String::as_str)),
        namespace: crate::search::index_source::path_namespace(volume_id),
        volume_id: volume_id.clone(),
        from_scope: !include_paths.is_empty(),
        include_paths,
    }
}

/// Whether a drive index can serve the volume a scope routed to.
///
/// A registered volume answers for itself (`Volume::capabilities`, the answer the
/// switcher's index badge and `Index::start_volume` read too). A saved server
/// nobody has connected isn't registered, but its path still names its kind, so
/// that answers instead. Any other unregistered volume (an unplugged phone, an
/// ejected drive) may well have an index on disk, so it gets its chance.
fn volume_can_be_indexed(volume_id: &VolumeId, scope_path: &str) -> bool {
    match crate::volume_registry::get_volume_manager().get(volume_id) {
        Some(volume) => volume.capabilities().can_be_indexed,
        None => cmdr_fs::volume::server_of_path(scope_path).is_none_or(|server| server.kind.can_be_indexed()),
    }
}

/// Run a search over its one target volume. Synchronous (opens a DB, reads an arena,
/// scans with rayon) — call inside `spawn_blocking`.
///
/// Returns `Err` for a scope that spans volumes ([`ScopeError`]) or a query the
/// engine rejects outright (invalid regex, too broad). A coverage gap (the scope's
/// volume has no index) is NOT an error: it rides back in
/// `SearchResult::uncovered_scopes` with an empty result set.
pub(crate) fn run_blocking(query: SearchQuery) -> Result<SearchResult, String> {
    // Record activity so the backstop timer doesn't evict a warm arena mid-use;
    // this covers the MCP path too (it has no dialog to touch activity for it).
    volumes::touch_activity();

    let target = resolve_target(&query).map_err(|e| e.to_string())?;

    let home_dir = super::host_home_dir();
    let scope = scope_pairs(&target.include_paths, home_dir.as_deref(), target.namespace);

    // For folders an earlier search read, which the index still doesn't cover. Asked in the live run's
    // order: the coverage answer first, then an arena that can honor it.
    let (load, plan, frontier) = if query.skip_index {
        // More rows of a search that read the disk. What it kept has them, and ❌ never the index.
        let question = coverage::coverage_without_index(&target.volume_id, &coverage::coverage_scopes(&target));
        let plan = ground::from_memory(&target.volume_id, &question.frontier);
        (VolumeLoad::NotIndexed, plan, Vec::new())
    } else if ground::has_any(&target.volume_id) {
        let question = coverage::coverage_of(&target.volume_id, &coverage::coverage_scopes(&target));
        let load = coverage::arena_for_coverage(&target.volume_id, target.from_scope, &question);
        let plan = ground::from_memory(&target.volume_id, &question.frontier);
        (load, plan, question.frontier)
    } else {
        (coverage::arena_for_index_only(&target), Plan::default(), Vec::new())
    };
    let loaded = match load {
        VolumeLoad::Loaded(v) => Some(v),
        VolumeLoad::NotIndexed => None,
        VolumeLoad::Failed(e) => {
            log::warn!("search: volume '{}' isn't searchable: {e}", target.volume_id);
            None
        }
    };

    // A server is a gap whole, which says it all.
    let tag_coverage = if target.can_be_indexed {
        disk_tags::coverage(&query, &target.volume_id, loaded.as_deref())
    } else {
        TagCoverage::AllRead
    };
    let weights = volumes::weights_for(&target.volume_id);
    let ctx = host_context(&weights, home_dir.as_deref());
    let answer = ground::answer(&query, &scope, loaded.as_deref(), &plan, &ctx).map_err(|e| e.to_string())?;
    let Some(half) = answer.half else {
        return Ok(uncovered_result(target, tag_coverage));
    };
    if !query.skip_index && plan.has_pieces() {
        volumes::mark_shown_beyond(&target.volume_id, &frontier);
    }

    Ok(SearchResult {
        entries: half.entries,
        total_count: half.total,
        // With no index, whatever memory hasn't got is a gap.
        uncovered_scopes: match loaded {
            Some(_) => Vec::new(),
            None => (scope.into_iter())
                .filter(|(_, canonical)| !plan.holds(canonical))
                .map(|(written, _)| written)
                .collect(),
        },
        unresolved_scopes: half.unresolved_scopes,
        target_volume_id: target.volume_id,
        tag_coverage,
        hidden_by_excludes: half.hidden.by_excludes,
        hidden_in_system_dirs: half.hidden.in_system_dirs,
    })
}

/// Run a search on `volume_id`'s arena ONLY if it's already in memory, for a
/// reader that must answer in milliseconds and may not pay for a load (the "Tell
/// me about this" card's largest files). `None`: no arena is loaded, so the
/// caller says the index can't tell yet, ❌ never "nothing found". A scope the
/// arena doesn't hold comes back in `unresolved_scopes`, as from [`run_blocking`].
///
/// Unlike [`run_blocking`] it doesn't touch activity: a card's read shouldn't keep
/// an arena nobody else uses in memory.
pub(crate) fn run_if_loaded(query: &SearchQuery, volume_id: &VolumeId) -> Option<Result<SearchResult, String>> {
    let loaded = volumes::get_loaded(volume_id)?;
    Some(run_on_loaded(query, volume_id, &loaded))
}

/// Run a search on `volume_id`'s index, loading its arena when it isn't warm, for a
/// caller that asks each volume itself and names every one it skipped (`find_copies`).
/// Index only: nothing is walked. `None`: no searchable index there (not indexed, or
/// a database that wouldn't open, logged), which the caller reports as such, ❌ never
/// as "nothing found". Synchronous, like [`run_blocking`].
pub(crate) fn run_blocking_on(query: &SearchQuery, volume_id: &VolumeId) -> Option<Result<SearchResult, String>> {
    volumes::touch_activity();
    let loaded = match coverage::arena_for_index_only(&target_on(query, volume_id)) {
        VolumeLoad::Loaded(v) => v,
        VolumeLoad::NotIndexed => return None,
        VolumeLoad::Failed(e) => {
            log::warn!("search: volume '{volume_id}' isn't searchable: {e}");
            return None;
        }
    };
    Some(run_on_loaded(query, volume_id, &loaded))
}

/// The covered half on an arena already in hand, as a whole result.
fn run_on_loaded(query: &SearchQuery, volume_id: &VolumeId, loaded: &LoadedVolume) -> Result<SearchResult, String> {
    let target = target_on(query, volume_id);
    let weights = volumes::weights_for(volume_id);
    let home_dir = super::host_home_dir();
    let half = search_covered_half(query, &target, loaded, &host_context(&weights, home_dir.as_deref()))
        .map_err(|error| error.to_string())?;
    Ok(SearchResult {
        entries: half.entries,
        total_count: half.total,
        uncovered_scopes: Vec::new(),
        unresolved_scopes: half.unresolved_scopes,
        target_volume_id: target.volume_id,
        tag_coverage: disk_tags::coverage(query, volume_id, Some(loaded)),
        hidden_by_excludes: half.hidden.by_excludes,
        hidden_in_system_dirs: half.hidden.in_system_dirs,
    })
}

/// Run one volume's search through the seam: the loaded volume answers as an
/// [`IndexSource`], and the scope paths go in beside their canonical forms. The
/// covered half of a live run is this same pass, which is what keeps "indexed or
/// not" a speed difference rather than a behavioral one.
fn search_covered_half(
    query: &SearchQuery,
    target: &Target,
    loaded: &LoadedVolume,
    ctx: &SearchContext<'_>,
) -> Result<CoveredHalf, SearchError> {
    let source = IndexSource(loaded);
    let scope = scope_pairs(&target.include_paths, ctx.home_dir, target.namespace);
    search_covered(&source, &source, query, &scope, ctx)
}

/// What a desktop search runs under: this machine's name rules and home folder,
/// and the volume's importance weights.
fn host_context<'a>(weights: &'a ImportanceWeights, home_dir: Option<&'a str>) -> SearchContext<'a> {
    SearchContext {
        rules: NameRules::host(),
        home_dir,
        weights,
    }
}

/// An empty result for a volume with no searchable index. The scope paths ride back as
/// an honest coverage gap when the user named them; an unscoped search reports nothing,
/// because nobody asked for the boot volume by name.
fn uncovered_result(target: Target, tag_coverage: TagCoverage) -> SearchResult {
    SearchResult {
        entries: Vec::new(),
        total_count: 0,
        uncovered_scopes: if target.from_scope {
            target.include_paths
        } else {
            Vec::new()
        },
        unresolved_scopes: Vec::new(),
        target_volume_id: target.volume_id,
        tag_coverage,
        hidden_by_excludes: 0,
        hidden_in_system_dirs: 0,
    }
}

/// Running a live search to its end, for the tests of what searches keep.
#[cfg(test)]
pub(super) mod testing {
    use super::live_run::run_live_blocking;
    use super::resolve_target;
    use crate::ignore_poison::IgnorePoison;
    use crate::search::live::events::CollectorSearchEventSink;
    use crate::search::live::{self, RunOrigin, WalkEnding};
    use crate::search::types::SearchQuery;
    use cmdr_fs::volume::VolumeId;

    /// What one live search said, start to end.
    pub(in crate::search) struct Ran {
        pub(in crate::search) paths: Vec<String>,
        pub(in crate::search) match_count: u32,
        pub(in crate::search) walk: WalkEnding,
    }

    /// Enter: one live search in the dialog.
    pub(in crate::search) fn run_live(query: SearchQuery, volume_id: &VolumeId) -> Ran {
        run_live_as("run-live", RunOrigin::Dialog { order: 1 }, query, volume_id)
    }

    /// The same, for a chosen asker.
    pub(in crate::search) fn run_live_as(
        run_id: &str,
        origin: RunOrigin,
        query: SearchQuery,
        volume_id: &VolumeId,
    ) -> Ran {
        run_live_into(run_id, origin, query, volume_id, &CollectorSearchEventSink::default())
    }

    /// The same, into a sink a test can watch.
    pub(in crate::search) fn run_live_into(
        run_id: &str,
        origin: RunOrigin,
        query: SearchQuery,
        volume_id: &VolumeId,
        sink: &CollectorSearchEventSink,
    ) -> Ran {
        let target = resolve_target(&query).expect("one volume");
        assert_eq!(
            target.volume_id,
            volume_id.clone(),
            "the scope routes to the volume under test"
        );
        let run = live::register(run_id, volume_id, origin);
        run_live_blocking(query, target, &run, sink);
        live::deregister(run_id);
        assert!(
            sink.errors.lock_ignore_poison().is_empty(),
            "{:?}",
            sink.errors.lock_ignore_poison()
        );
        let ended = {
            let stopped = sink
                .cancelled
                .lock_ignore_poison()
                .first()
                .map(|end| (end.match_count, end.coverage.walk));
            let complete = sink
                .complete
                .lock_ignore_poison()
                .first()
                .map(|end| (end.match_count, end.coverage.walk));
            stopped.or(complete).expect("every run has a last word")
        };
        Ran {
            paths: sink.rows().into_iter().map(|row| row.path).collect(),
            match_count: ended.0,
            walk: ended.1,
        }
    }
}

#[cfg(test)]
mod tests;
