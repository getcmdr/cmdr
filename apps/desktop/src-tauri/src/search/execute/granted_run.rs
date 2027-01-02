//! A search for a caller a person gave some places: the index's answer over those places alone.
//!
//! ❗ **Nothing here may say what's outside**, by a row, a count, a coverage line, or a longer wait:
//!
//! - **The rows outside are left out before anything matches or counts them** (`SearchRows::left_out`),
//!   so the total, the ranking, the row cap, and the "hidden by excludes" count are over what's inside.
//! - **A folder's size isn't said, sorted by, or filtered on.** It counts everything below the folder,
//!   the places left out included.
//! - **A folder that holds ground outside has no importance.** How much a folder matters comes from what's below it
//!   too, so files right in it would move up or down with what's in the places left out. Every other folder keeps
//!   its weight, as in a person's search ([`weights_inside`]).
//! - **Nothing is walked, and no read of the disk is joined.** A read goes down into whatever is there, and
//!   other searches share it, so its length and its folder count would speak of places outside. The folders
//!   inside that the index doesn't cover are answered beside the rows instead.
//! - **What the index can't answer for is named only where it's inside.**

use cmdr_fs::volume::VolumeId;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use cmdr_fs::entry::TagRef;
use cmdr_search::RowMatcher;
use cmdr_search::RowSet;
use cmdr_search::arena::reconstruct_path_from_index;
use rayon::prelude::*;

use super::coverage::{arena_for_coverage, coverage_kind, coverage_of, coverage_scopes};
use super::live_run::{CollectedSearchError, INDEX_UNREADABLE, collected, refused_by};
use super::{Target, host_context};
use crate::ignore_poison::IgnorePoison;
use crate::search::NameRules;
use crate::search::disk_tags;
use crate::search::engine::ResolvedScope;
use crate::search::index::SearchIndex;
use crate::search::index_source::{IndexSource, scope_pairs};
use crate::search::live::{
    CoverageFacts, LiveAnswer, LiveRun, ResultStream, RunSink, SearchPhase, SearchRunError, UnresolvedScope, WalkEnding,
};
use crate::search::matcher::{CompiledQuery, Evaluator};
use crate::search::query::to_index_relative;
use crate::search::ranking::ImportanceWeights;
use crate::search::seam::{
    CoveredHalf, DirSizeSource, SearchError, SearchRows, SourceError, resolve_scope, search_covered,
};
use crate::search::types::SearchQuery;
use crate::search::volumes::{self, LoadedVolume, VolumeLoad};

/// Whether the caller was given the place at an absolute app path.
pub(crate) type Inside = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// The folders of a volume, by its id, whose importance speaks of ground outside.
pub(crate) type HoldingOutside = Arc<dyn Fn(&VolumeId) -> Vec<String> + Send + Sync>;

/// Rows a judging task takes, as the engine's own scan chunks.
const CHUNK_ROWS: usize = 32_768;

/// [`run_live_collected`](super::run_live_collected) for a caller working inside `inside`, and the folders
/// inside that the index doesn't cover, whose files the answer can't have.
pub(crate) fn run_granted_collected(
    query: SearchQuery,
    on_volume: Option<&VolumeId>,
    budget: std::time::Duration,
    inside: Inside,
    holding_outside: HoldingOutside,
) -> Result<(LiveAnswer, Vec<String>), CollectedSearchError> {
    let not_covered: Arc<Mutex<Vec<String>>> = Arc::default();
    let found = Arc::clone(&not_covered);
    let answer = collected(query, on_volume, budget, move |query, target, run, sink| {
        run_granted(query, &target, run, sink, (&inside, &holding_outside), &found);
    })?;
    let not_covered = std::mem::take(&mut *not_covered.lock_ignore_poison());
    Ok((answer, not_covered))
}

fn run_granted(
    query: SearchQuery,
    target: &Target,
    run: &LiveRun,
    sink: &dyn RunSink,
    (inside, holding_outside): (&Inside, &HoldingOutside),
    not_covered: &Mutex<Vec<String>>,
) {
    let mut stream = ResultStream::new(run, sink, &query);
    stream.announce(SearchPhase::ResolvingCoverage);
    let volume_id = &target.volume_id;
    // The strict guard, whatever the index holds: the arena's own one turns on how many entries the whole
    // drive has.
    if let Err(e) = CompiledQuery::compile(&query, Evaluator::LiveWalk, &NameRules::host(), None) {
        stream.fail(SearchRunError::Query, e.to_string());
        return;
    }
    if !target.can_be_indexed {
        stream.finish(CoverageFacts {
            uncovered_scopes: target.include_paths.clone(),
            ..CoverageFacts::new(
                WalkEnding::NothingToWalk,
                crate::search::live::CoverageKind::Live,
                volume_id.clone(),
            )
        });
        return;
    }

    let scopes = coverage_scopes(target);
    let mut question = coverage_of(volume_id, &scopes);
    let loaded = match arena_for_coverage(volume_id, target.from_scope, &question) {
        VolumeLoad::Loaded(loaded) => Some(loaded),
        VolumeLoad::NotIndexed => None,
        VolumeLoad::Failed(e) => {
            log::warn!("Granted search: volume '{volume_id}' isn't searchable: {e}");
            stream.fail(SearchRunError::IndexUnreadable, INDEX_UNREADABLE.to_string());
            return;
        }
    };
    question.frontier.retain(|folder| inside(folder));
    let mut unreadable = question.unreadable;
    for folders in [
        &mut unreadable.permission_denied,
        &mut unreadable.off_limits,
        &mut unreadable.declined,
        &mut unreadable.abandoned,
    ] {
        folders.retain(|folder| inside(folder));
    }

    let half = match loaded
        .as_deref()
        .map(|loaded| answer(&query, target, loaded, inside, holding_outside))
    {
        None => None,
        Some(Ok(half)) => Some(half),
        Some(Err(error)) => {
            let (error, message) = refused_by(error, volume_id);
            stream.fail(error, message);
            return;
        }
    };
    let mut unresolved = Vec::new();
    if let Some(half) = half {
        unresolved = half.unresolved_scopes;
        stream.add_indexed(half.entries, half.total, half.hidden);
    }
    // A scope the index has never heard of is among the folders it doesn't cover, which says it.
    unresolved.retain(|scope| !question.frontier.contains(&target.canonical_scope(scope)));
    let kind = coverage_kind(&question.frontier, &scopes);
    let tag_coverage = disk_tags::coverage(&query, volume_id, loaded.as_deref());
    *not_covered.lock_ignore_poison() = question.frontier;
    stream.finish(CoverageFacts {
        unreadable,
        unresolved_scopes: unresolved
            .into_iter()
            .map(|path| UnresolvedScope { path, walked: false })
            .collect(),
        tag_coverage,
        ..CoverageFacts::new(WalkEnding::NothingToWalk, kind, volume_id.clone())
    });
}

/// The index's answer over the rows that are inside.
fn answer(
    query: &SearchQuery,
    target: &Target,
    loaded: &LoadedVolume,
    inside: &Inside,
    holding_outside: &HoldingOutside,
) -> Result<CoveredHalf, SearchError> {
    let home_dir = crate::search::host_home_dir();
    let scope = scope_pairs(&target.include_paths, home_dir.as_deref(), target.namespace);
    let index = IndexSource(loaded);
    let source = OnlyInside {
        left_out: rows_outside(query, &index, &scope, inside, home_dir.as_deref())?,
        index,
    };
    let weights = weights_inside(&target.volume_id, loaded.mount_root.as_deref(), holding_outside);
    search_covered(
        &source,
        &source,
        query,
        &scope,
        &host_context(&weights, home_dir.as_deref()),
    )
}

/// The volume's importance weights without the ones that speak of ground outside: a folder with none ranks as one
/// nobody scored.
fn weights_inside(
    volume_id: &VolumeId,
    mount_root: Option<&str>,
    holding_outside: &HoldingOutside,
) -> ImportanceWeights {
    let mut weights = (*volumes::weights_for(volume_id)).clone();
    for folder in holding_outside(volume_id) {
        // The weights are keyed by the index's own paths, which start at the volume's root.
        if let Some(folder) = to_index_relative(&folder, mount_root) {
            weights.remove(&folder);
        }
    }
    weights
}

/// The rows the query matches in the scope that aren't inside. A row it doesn't match needs no judging: the
/// scan drops it by itself.
fn rows_outside(
    query: &SearchQuery,
    index: &IndexSource<'_>,
    scope: &[(String, String)],
    inside: &Inside,
    home_dir: Option<&str>,
) -> Result<RowSet, SearchError> {
    let arena = index.arena();
    let rows: Vec<usize> = match resolve_scope(index, scope)?.scope {
        ResolvedScope::Whole => (0..arena.len()).collect(),
        ResolvedScope::Ids(ids) => arena.subtree_rows(&ids.into_iter().collect()),
        ResolvedScope::Nothing => Vec::new(),
    };
    let compiled = CompiledQuery::compile(query, Evaluator::LiveWalk, &NameRules::host(), home_dir)?;
    let prefix = index.path_prefix();
    let matcher = RowMatcher::new(&compiled, arena, prefix, home_dir);
    let outside: Vec<usize> = rows
        .par_chunks(CHUNK_ROWS)
        .flat_map_iter(|chunk| {
            // A `Regex` of its own per chunk, as the engine's scan has.
            let mut matcher = matcher.for_chunk();
            chunk
                .iter()
                .copied()
                .filter(move |&row| matcher.matches(row) && !inside(&path_of(arena, row, prefix)))
        })
        .collect();
    let mut left_out = RowSet::default();
    for row in outside {
        left_out.insert(row);
    }
    Ok(left_out)
}

/// The absolute path of the entry at `row`, in an index rooted at `prefix`.
fn path_of(arena: &SearchIndex, row: usize, prefix: &str) -> String {
    let below = reconstruct_path_from_index(arena, arena.id(row));
    match below.as_str() {
        "/" if !prefix.is_empty() => prefix.to_string(),
        _ => format!("{}{below}", prefix.strip_suffix('/').unwrap_or(prefix)),
    }
}

/// The index without the rows outside, and without any folder's size.
struct OnlyInside<'a> {
    index: IndexSource<'a>,
    left_out: RowSet,
}

impl SearchRows for OnlyInside<'_> {
    fn arena(&self) -> &SearchIndex {
        self.index.arena()
    }

    fn path_prefix(&self) -> &str {
        self.index.path_prefix()
    }

    fn resolve_scope(&self, index_paths: &[&str]) -> Result<Vec<Option<i64>>, SourceError> {
        self.index.resolve_scope(index_paths)
    }

    fn left_out(&self) -> Option<&RowSet> {
        Some(&self.left_out)
    }

    fn tagged(&self, query: &SearchQuery) -> Result<HashSet<i64>, SourceError> {
        self.index.tagged(query)
    }

    fn tags_of(&self, ids: &[i64]) -> Result<Vec<Vec<TagRef>>, SourceError> {
        self.index.tags_of(ids)
    }
}

/// ❗ No size for any folder: a filter by size keeps files alone, and an order by size puts folders last.
impl DirSizeSource for OnlyInside<'_> {
    fn in_range(&self, _min: Option<u64>, _max: Option<u64>) -> Result<HashMap<i64, u64>, SourceError> {
        Ok(HashMap::new())
    }

    fn of(&self, ids: &[i64]) -> Result<Vec<Option<u64>>, SourceError> {
        Ok(vec![None; ids.len()])
    }
}
