//! What the index can't answer for, and the arena that answer may be honored
//! against.
//!
//! A live run asks this question first and builds everything else on the answer:
//! the frontier is the ground the walk reads, the covered half is what's left,
//! and the tokens decide whether the arena is allowed to serve it (Decision 12).
//! The model lives apart from the run that consumes it (`live_run.rs`) because
//! it's the half that's decided before anything is emitted, and it answers on
//! its own terms: `coverage_kind` is pure, and the two index reads say nothing
//! about how a run reports.

use crate::index_host::index;
use cmdr_fs::volume::VolumeId;
use cmdr_index::{CoverageDimension, CoverageToken};

use super::Target;
use crate::search::live::{CoverageKind, UnreadableGround};
use crate::search::volumes::{self, VolumeLoad};

/// Fold one scope's coverage answer into what nothing is going to walk, keeping
/// the index's four causes apart (`crates/cmdr-index`'s `UnreadableCause`).
fn fold_unreadable(ground: &mut UnreadableGround, map: &cmdr_index::CoverageMap) {
    ground.permission_denied.extend(map.permission_denied.iter().cloned());
    ground.off_limits.extend(map.off_limits.iter().cloned());
    ground.declined.extend(map.declined.iter().cloned());
    ground.abandoned.extend(map.abandoned.iter().cloned());
}

/// A coverage answer over a query's scopes, merged.
pub(super) struct CoverageQuestion {
    /// The scope paths it was asked about.
    pub(super) scopes: Vec<String>,
    /// Every frontier root, across every scope path.
    pub(super) frontier: Vec<String>,
    /// Every directory nothing will walk, across every scope path.
    pub(super) unreadable: UnreadableGround,
    /// The token each answer carried. All of them have to match the arena's for
    /// the covered half to be trustworthy (Decision 12).
    pub(super) tokens: Vec<CoverageToken>,
    /// When the LAST of those reads finished, so an arena can say it was built
    /// after all of them. Stamped at the end rather than the start on purpose: it
    /// under-claims the question's age, which costs a rebuild rather than serving
    /// an answer the arena can't back (Decision 12).
    pub(super) answered_at: std::time::Instant,
}

/// How many folders the coverage question may look at where somebody is typing: about 10 ms. A settled
/// index of 6.5 M entries takes 7,762 (`docs/notes/coverage-frontier-query-2026-08-05.md`), and one in the
/// middle of a first scan takes every folder listed so far.
const FOLDERS_WHILE_TYPING: usize = 10_000;

/// Ask the index what it can't answer for, over every scope path in turn.
pub(super) fn coverage_of(volume_id: &VolumeId, scopes: &[String]) -> CoverageQuestion {
    coverage_within(volume_id, scopes, usize::MAX).expect("no index has that many folders")
}

/// The same, or `None` where one scope takes looking at more than `most_folders`.
fn coverage_within(volume_id: &VolumeId, scopes: &[String], most_folders: usize) -> Option<CoverageQuestion> {
    let mut question = CoverageQuestion {
        scopes: scopes.to_vec(),
        frontier: Vec::new(),
        unreadable: UnreadableGround::default(),
        tokens: Vec::new(),
        answered_at: std::time::Instant::now(),
    };
    for scope in scopes {
        match index().coverage(volume_id, scope, CoverageDimension::Listing, most_folders) {
            Ok(None) => return None,
            Ok(Some(map)) => {
                fold_unreadable(&mut question.unreadable, &map);
                question.frontier.extend(map.frontier);
                question.tokens.push(map.token);
            }
            Err(e) => {
                // An index that can't say what it covers can't be trusted to have
                // covered anything, so the scope goes to the walk whole — the same
                // conservative answer the coverage query gives itself when the
                // exclusion policy stamp doesn't match.
                log::warn!("Live search: no coverage answer for '{scope}': {e}");
                question.frontier.push(scope.clone());
            }
        }
    }
    question.answered_at = std::time::Instant::now();
    question.frontier.sort_unstable();
    question.frontier.dedup();
    question.unreadable.settle();
    Some(question)
}

/// The question of a search that leaves the index out (`SearchQuery::skip_index`): every scope is ground to
/// read, however well the index knows it.
///
/// Except a scope Cmdr reads by no walk (a NAS snapshot tree), which a read takes for granted in what it's
/// asked for. The index's other reasons are its own word, so the read finds them out again.
pub(super) fn coverage_without_index(volume_id: &VolumeId, scopes: &[String]) -> CoverageQuestion {
    let mut question = coverage_of(volume_id, scopes);
    let mut declined = std::mem::take(&mut question.unreadable).declined;
    declined.retain(|folder| scopes.contains(folder));
    question.frontier = scopes
        .iter()
        .filter(|scope| !declined.contains(scope))
        .cloned()
        .collect();
    question.frontier.sort_unstable();
    question.frontier.dedup();
    question.unreadable.declined = declined;
    question
}

/// The scope paths to ask about: the query's own include paths, canonicalized the
/// same way the index-side resolution canonicalizes them (a symlinked `/tmp` and
/// the index's `/private/tmp` have to be the same folder), or the whole volume
/// when the query has no scope.
pub(super) fn coverage_scopes(target: &Target) -> Vec<String> {
    if target.include_paths.is_empty() {
        return vec![volumes::whole_volume(&target.volume_id)];
    }
    target
        .include_paths
        .iter()
        .map(|path| target.canonical_scope(path))
        .collect()
}

/// Which ground a run's answer is drawn from, decided by the coverage question
/// and nothing downstream of it.
///
/// A scope root that is itself a frontier root was covered by NOTHING, so a run
/// where that holds for every scope answers entirely off the walk. One where it
/// holds for none of them still had ground to walk somewhere below, which is the
/// mixed case. Pure, because it's the measure of how often a search still needs
/// to walk at all and that number is worth being able to test.
pub(super) fn coverage_kind(frontier: &[String], scopes: &[String]) -> CoverageKind {
    if frontier.is_empty() {
        return CoverageKind::Covered;
    }
    if scopes.iter().all(|scope| frontier.contains(scope)) {
        return CoverageKind::Live;
    }
    CoverageKind::Mixed
}

/// The arena a coverage answer may be honored against (Decision 12).
///
/// A coverage answer that calls a subtree covered is a promise the arena holds
/// its rows. An index that listed a folder since the arena was read breaks that
/// promise, and after a search showed what's in that folder the symptom is silent:
/// it isn't uncovered any more, so memory isn't asked, the arena doesn't have it,
/// and the same query returns FEWER results than the first time.
///
/// So: catch the arena up ([`volumes::catch_up_volume`]: append the rows created
/// since it was read) when it can't honor the answer
/// ([`LoadedVolume::honors`](crate::search::volumes::LoadedVolume::honors))
/// AND either the search is limited to a folder (`from_scope`, and the scope isn't
/// the volume's own root), where a file made a moment ago has to be found, or the index has
/// listed a folder in this scope that it didn't cover when the arena was read or a search showed it ([`volumes::was_taken_over`]). Without the freshness test,
/// every such query would pay a catch-up. An arena that [`volumes::owes_a_whole_read`] never serves. A search of a whole drive leaves the rest to
/// ordinary index lag: a boot disk's background indexer moves the token several times a
/// second, so it would catch up in front of nearly every search.
pub(super) fn arena_for_coverage(volume_id: &VolumeId, from_scope: bool, question: &CoverageQuestion) -> VolumeLoad {
    let load = volumes::ensure_volume(volume_id);
    let VolumeLoad::Loaded(ref loaded) = load else {
        return load;
    };
    let owes_a_whole_read = volumes::owes_a_whole_read(volume_id, loaded, &question.tokens);
    if !owes_a_whole_read && loaded.honors(question.answered_at, &question.tokens) {
        // Either the rows the answer was computed against, or a superset of them
        // read after it.
        volumes::note_in_step(volume_id, &question.scopes, &question.frontier);
        return load;
    }
    let in_a_folder = from_scope && !loaded.is_whole(question.scopes.iter().map(String::as_str));
    if !owes_a_whole_read && !in_a_folder && !volumes::was_taken_over(volume_id, &question.scopes, &question.frontier) {
        return load;
    }
    // Caught up strictly after the coverage answer was taken, so it holds every
    // row that answer calls covered, whatever else landed meanwhile. Our handle
    // goes first: while we hold it, the catch-up would have to copy the arena
    // rather than extend it.
    log::debug!("Live search: catching up '{volume_id}'s arena, the index has moved on since");
    drop(load);
    let load = volumes::catch_up_volume(volume_id, question.answered_at);
    // Not if it gave up waiting for memory: the mark stays, for the next search to catch up.
    if matches!(&load, VolumeLoad::Loaded(loaded) if loaded.honors(question.answered_at, &question.tokens)) {
        volumes::note_in_step(volume_id, &question.scopes, &question.frontier);
    }
    load
}

/// The arena for a search the index alone answers, with nothing kept in memory for the volume: typing, and
/// an agent's look at one index.
///
/// Limited to a folder, it has every row the index holds now, so a file made a moment ago is found. Over a
/// whole drive it's the arena there is, unless that may lack a folder the index has listed since
/// ([`volumes::may_lack_a_folder`]). In the middle of a long walk finding out costs more than what it would
/// save, so past [`FOLDERS_WHILE_TYPING`] the arena catches up without asking. The marks stay then, for the
/// first search after the walk to settle.
pub(super) fn arena_for_index_only(target: &Target) -> VolumeLoad {
    let volume_id = &target.volume_id;
    let asked_at = std::time::Instant::now();
    let token = index().coverage_token(volume_id);
    let load = volumes::ensure_volume(volume_id);
    let VolumeLoad::Loaded(ref loaded) = load else {
        return load;
    };
    if volumes::owes_a_whole_read(volume_id, loaded, &[token]) {
        drop(load);
        return volumes::catch_up_volume(volume_id, asked_at);
    }
    if loaded.honors(asked_at, &[token]) {
        return load;
    }
    let scopes = coverage_scopes(target);
    let whole = !target.from_scope || loaded.is_whole(scopes.iter().map(String::as_str));
    if whole && !volumes::may_lack_a_folder(volume_id) {
        return load;
    }
    // Our handle goes first, or a catch-up has to copy the arena.
    drop(load);
    if whole && let Some(question) = coverage_within(volume_id, &scopes, FOLDERS_WHILE_TYPING) {
        return arena_for_coverage(volume_id, target.from_scope, &question);
    }
    volumes::catch_up_volume(volume_id, asked_at)
}
