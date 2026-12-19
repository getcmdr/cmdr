//! The `find_copies` tool: for each file it's given, the files elsewhere that hold the same bytes.
//! Proof, not a guess: same size is only how a candidate is found, and only a byte-for-byte
//! comparison makes it a copy. `../DETAILS.md` § The tool catalog.
//!
//! - **Candidates come from the drive index by size**, through the search arenas
//!   (`search::run_blocking_on`, one volume at a time): no migration, no stored hashes, no
//!   background hashing. Every indexed, connected volume by default, or the `scope` places. A
//!   volume it didn't search is named in `notSearched`, ❌ never left out silently.
//! - **Only candidates are read**, under a per-call byte allowance and time budget, cancelable
//!   with the turn's Stop. A candidate past either is `notChecked`, ❌ never counted as different.
//! - **The comparison is Synchronize folders' own** (`cmdr_sync::content::compare_content`): a
//!   stall or a read that fails is `unreadable`, ❌ never `different`, and a read is never dropped
//!   mid-chunk (that wedges MTP).
//! - **A copy that wouldn't keep the bytes isn't offered**: trash and recycle folders and the
//!   search's system, build, and cache folders aren't searched, and a symlink on a local disk is
//!   no copy (trashing its target would break it).
//! - No hash and no byte ever reaches the model: only places and counts.

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::rt::Runtime as FsRuntime;
use cmdr_fs::volume::{Volume, VolumeError};
use cmdr_sync::content::compare_content;
use cmdr_sync::model::ContentOutcome;
use futures_util::stream::{self, StreamExt as _};
use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Runtime};
use tokio_util::sync::CancellationToken;

use super::{ToolError, ToolResult, fit_to_result_budget};
use crate::file_system::volume::manager::get_volume_manager;
use crate::location::Location;
use crate::location::miss::{LocationMissResult, MissToken, volume_not_connected};
use crate::location::resolve::{LocationInput, ResolvedLocation, VolumeFacts, resolve};
use crate::search::{SearchQuery, format_size};
use crate::sync::app::app_sync;
use crate::tools::policy::ToolCtx;

/// The most files one call proves.
const MAX_FILES: usize = 20;
/// The most same-size rows one volume's search hands back per file; `total_count` counts past it.
const CANDIDATES_PER_VOLUME: u32 = 200;
/// The most candidates one file is compared against; the rest are `notChecked`.
const COMPARES_PER_FILE: usize = 50;
/// Candidate bytes one call may compare (each comparison reads that much on both sides).
pub(crate) const BYTE_ALLOWANCE: u64 = 1 << 30;
/// How long one call's comparisons may run before the rest are `notChecked`.
pub(crate) const TIME_BUDGET: Duration = Duration::from_secs(45);
/// Comparisons in flight at once, before the volumes' own ceilings.
const COMPARES_IN_FLIGHT: usize = 4;
/// How many copies a file's row names; `copyCount` has them all.
const COPIES_SHOWN: usize = 20;
/// How long a local disk's link check may take before the candidate counts as unreadable.
const LINK_CHECK_WAIT: Duration = Duration::from_secs(5);

/// Folders a deleted file waits in. A copy in one is on its way out, so it proves nothing. Globs,
/// on top of the search's own system tier (which holds `.Trash`).
const RECYCLE_FOLDERS: &[&str] = &[
    "@Recycle",
    "#recycle",
    "$RECYCLE.BIN",
    ".Trashes",
    ".Trash-*",
    ".recycle",
];

// ── The proof: one original against its candidates ────────────────────────────

/// The file a call asked about, as a volume reads it.
pub(crate) struct Original {
    pub volume: Arc<dyn Volume>,
    pub path: AppPathBuf,
    pub size: u64,
}

/// A same-size file the index found, and the volume that reads it.
pub(crate) struct Candidate {
    pub location: Location,
    pub volume: Arc<dyn Volume>,
    pub path: AppPathBuf,
}

/// What the bytes said about one original's candidates.
// DEFAULT-OK: nothing compared yet is a tally of zeros.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Tally {
    /// Byte-identical, by path.
    pub copies: Vec<Location>,
    pub same_size_different: u64,
    pub unreadable: u64,
    /// Found but not compared: past the per-file cap, the byte allowance, or the time budget.
    pub not_checked: u64,
}

/// The byte allowance one call shares across its files.
pub(crate) struct Allowance {
    pub bytes_left: u64,
    /// A candidate was turned away for want of bytes.
    pub ran_out: bool,
}

impl Allowance {
    pub(crate) fn new(bytes: u64) -> Self {
        Self {
            bytes_left: bytes,
            ran_out: false,
        }
    }
}

enum Settled {
    Copy,
    Different,
    Unreadable,
    NotChecked,
    /// A symlink: no copy, and no count.
    Link,
}

/// Compares `original` against each candidate, a few at a time, within `allowance` and until
/// `stop` fires. Candidates are tried in the order given.
pub(crate) async fn confirm(
    original: &Original,
    candidates: Vec<Candidate>,
    allowance: &mut Allowance,
    runtime: &FsRuntime,
    stop: &CancellationToken,
) -> Tally {
    let mut tally = Tally::default();
    let mut admitted = Vec::new();
    for candidate in candidates {
        if admitted.len() >= COMPARES_PER_FILE {
            tally.not_checked += 1;
            continue;
        }
        if original.size > allowance.bytes_left {
            allowance.ran_out = true;
            tally.not_checked += 1;
            continue;
        }
        allowance.bytes_left -= original.size;
        admitted.push(candidate);
    }
    // Never more at once than either side runs: one on an MTP phone.
    let slots = admitted
        .iter()
        .fold(
            COMPARES_IN_FLIGHT.min(original.volume.max_concurrent_ops()),
            |slots, c| slots.min(c.volume.max_concurrent_ops()),
        )
        .max(1);
    let settled: Vec<(Location, Settled)> = stream::iter(admitted)
        .map(|candidate| async move {
            let settled = settle(original, &candidate, runtime, stop).await;
            (candidate.location, settled)
        })
        .buffer_unordered(slots)
        .collect()
        .await;
    for (location, settled) in settled {
        match settled {
            Settled::Copy => tally.copies.push(location),
            Settled::Different => tally.same_size_different += 1,
            Settled::Unreadable => tally.unreadable += 1,
            Settled::NotChecked => tally.not_checked += 1,
            Settled::Link => {}
        }
    }
    tally
        .copies
        .sort_by(|a, b| (&a.volume_id, &a.path).cmp(&(&b.volume_id, &b.path)));
    tally
}

async fn settle(original: &Original, candidate: &Candidate, runtime: &FsRuntime, stop: &CancellationToken) -> Settled {
    if stop.is_cancelled() {
        return Settled::NotChecked;
    }
    match link_check(candidate).await {
        LinkCheck::File => {}
        LinkCheck::Link => return Settled::Link,
        LinkCheck::Silent => return Settled::Unreadable,
    }
    let outcome = compare_content(
        (&original.volume, &original.path),
        (&candidate.volume, &candidate.path),
        original.size,
        runtime,
        stop,
        &|_| {},
    )
    .await;
    match outcome {
        Some(ContentOutcome::Same) => Settled::Copy,
        Some(ContentOutcome::Differs) => Settled::Different,
        Some(ContentOutcome::Unreadable(_)) => Settled::Unreadable,
        None => Settled::NotChecked,
    }
}

enum LinkCheck {
    File,
    Link,
    /// The disk didn't answer, or the file is gone.
    Silent,
}

/// Whether a candidate on a local disk is a symlink: a read follows it, so its bytes would match
/// its target's. Only a local disk is asked: there the stat runs on the blocking pool, so a
/// timeout drops nothing mid-read. A remote backend's metadata read isn't dropped early, so it
/// isn't asked; its reads don't follow links to another file the way a local open does.
async fn link_check(candidate: &Candidate) -> LinkCheck {
    if candidate.volume.local_path().is_none() {
        return LinkCheck::File;
    }
    match tokio::time::timeout(LINK_CHECK_WAIT, candidate.volume.get_metadata(&candidate.path)).await {
        Ok(Ok(entry)) if entry.is_symlink => LinkCheck::Link,
        Ok(Ok(_)) => LinkCheck::File,
        Ok(Err(_)) | Err(_) => LinkCheck::Silent,
    }
}

// ── Where to look ─────────────────────────────────────────────────────────────

/// One index to search, and the scope paths on it (`None`: the whole volume).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Area {
    pub index_volume_id: String,
    pub name: String,
    pub include_paths: Option<Vec<String>>,
}

/// A volume the call didn't look on, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NotSearched {
    pub volume_id: String,
    pub name: String,
    /// `notConnected` (nothing can read its bytes), `notIndexed` (nothing lists its sizes), or
    /// `indexUnreadable` (its index wouldn't open or answer; logged).
    pub reason: &'static str,
}

/// The indexes a call searches, and the volumes it skips. With no scope, every connected volume
/// with an index, each index once (a cloud drive lives in the boot disk's).
pub(crate) fn areas_everywhere(facts: &VolumeFacts) -> (Vec<Area>, Vec<NotSearched>) {
    let mut areas: Vec<Area> = Vec::new();
    let mut skipped = Vec::new();
    for volume in &facts.volumes {
        let skip = |reason| NotSearched {
            volume_id: volume.id.clone(),
            name: volume.name.clone(),
            reason,
        };
        if !volume.live {
            skipped.push(skip("notConnected"));
            continue;
        }
        if !(volume.index.live || volume.index.stored) {
            skipped.push(skip("notIndexed"));
            continue;
        }
        let index_id = &volume.index.volume_id;
        if areas.iter().any(|area| &area.index_volume_id == index_id) {
            continue;
        }
        let name = facts
            .get(index_id)
            .map_or_else(|| volume.name.clone(), |owner| owner.name.clone());
        areas.push(Area {
            index_volume_id: index_id.clone(),
            name,
            include_paths: None,
        });
    }
    (areas, skipped)
}

/// The indexes a scope's places sit in, or the first place that can't be searched as the answer.
fn areas_in_scope(facts: &VolumeFacts, scope: &[LocationInput]) -> Result<Vec<Area>, Box<LocationMissResult>> {
    let mut areas: Vec<Area> = Vec::new();
    for input in scope {
        let resolved = resolve(facts, input).map_err(|miss| Box::new(miss.into()))?;
        if !resolved.live {
            return Err(Box::new(volume_not_connected(facts, &resolved)));
        }
        let index_id = &resolved.index.volume_id;
        match areas.iter_mut().find(|area| &area.index_volume_id == index_id) {
            Some(area) => area
                .include_paths
                .get_or_insert_with(Vec::new)
                .push(resolved.location.path.clone()),
            None => areas.push(Area {
                index_volume_id: index_id.clone(),
                name: resolved.name.clone(),
                include_paths: Some(vec![resolved.location.path.clone()]),
            }),
        }
    }
    Ok(areas)
}

/// The search for files of exactly `size` bytes in one area.
fn size_query(size: u64, area: &Area) -> SearchQuery {
    SearchQuery {
        name_pattern: None,
        pattern_type: Default::default(),
        min_size: Some(size),
        max_size: Some(size),
        modified_after: None,
        modified_before: None,
        is_directory: Some(false),
        include_paths: area.include_paths.clone(),
        exclude_dir_names: Some(RECYCLE_FOLDERS.iter().map(|glob| (*glob).to_string()).collect()),
        include_path_ids: None,
        limit: CANDIDATES_PER_VOLUME,
        case_sensitive: None,
        sort_by: None,
        exclude_system_dirs: Some(true),
        count_only: false,
    }
}

/// What one area's index said for a size.
enum Found {
    Rows {
        paths: Vec<String>,
        past_limit: u64,
    },
    /// The area can't be searched, for the `notSearched` reason given.
    Skipped(&'static str),
}

async fn search_area(size: u64, area: &Area) -> Found {
    let query = size_query(size, area);
    let volume_id = area.index_volume_id.clone();
    let answer = tokio::task::spawn_blocking(move || crate::search::run_blocking_on(&query, &volume_id)).await;
    match answer {
        Ok(None) => Found::Skipped("notIndexed"),
        Ok(Some(Err(message))) => {
            log::warn!(target: "tools::find_copies", "size search on '{}' didn't run: {message}", area.index_volume_id);
            Found::Skipped("indexUnreadable")
        }
        Err(join) => {
            log::warn!(target: "tools::find_copies", "size search on '{}' stopped: {join}", area.index_volume_id);
            Found::Skipped("indexUnreadable")
        }
        Ok(Some(Ok(result))) => {
            let past_limit = u64::from(result.total_count).saturating_sub(result.entries.len() as u64);
            let paths = result
                .entries
                .into_iter()
                .filter(|entry| !entry.is_directory)
                .map(|entry| entry.path)
                .collect();
            Found::Rows { paths, past_limit }
        }
    }
}

// ── One file ──────────────────────────────────────────────────────────────────

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FileAnswer {
    /// The file as asked.
    file: LocationInput,
    /// `checked`, `empty` (no bytes to prove: every empty file matches), `notAFile`,
    /// `unreadable`, `notReached` (the budget ran out first), or `miss`.
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    miss: Option<LocationMissResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    location: Option<Location>,
    #[serde(skip_serializing_if = "Option::is_none")]
    size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    size_human: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    copies: Option<Vec<Location>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    copy_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    same_size_different: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    unreadable: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    not_checked: Option<u64>,
}

impl FileAnswer {
    fn with_status(file: &LocationInput, status: &'static str) -> Self {
        Self {
            file: file.clone(),
            status,
            miss: None,
            location: None,
            size: None,
            size_human: None,
            copies: None,
            copy_count: None,
            same_size_different: None,
            unreadable: None,
            not_checked: None,
        }
    }
}

/// The original a call names, or the answer that stands in for its row.
async fn place_original(
    facts: &VolumeFacts,
    input: &LocationInput,
) -> Result<(ResolvedLocation, Original), Box<FileAnswer>> {
    let resolved = match resolve(facts, input) {
        Ok(resolved) if resolved.live => resolved,
        Ok(resolved) => {
            return Err(Box::new(FileAnswer {
                miss: Some(volume_not_connected(facts, &resolved)),
                ..FileAnswer::with_status(input, "miss")
            }));
        }
        Err(miss) => {
            return Err(Box::new(FileAnswer {
                miss: Some(miss.into()),
                ..FileAnswer::with_status(input, "miss")
            }));
        }
    };
    let missed = |token, detail: &str| {
        Box::new(FileAnswer {
            miss: Some(LocationMissResult::on(&resolved.location, token, detail.to_string())),
            ..FileAnswer::with_status(input, "miss")
        })
    };
    let Ok(path) = crate::commands::wire_path::read_on_volume(&resolved.location.path) else {
        return Err(missed(MissToken::NotFound, "That isn't a file path Cmdr can read."));
    };
    let Some(volume) = get_volume_manager()
        .resolve(&resolved.location.volume_id, &path)
        .await
        .volume
    else {
        return Err(missed(
            MissToken::Unreachable,
            "That volume isn't answering right now. It may have been disconnected.",
        ));
    };
    // A local stat runs on the blocking pool, so only it may be given up on (see `link_check`).
    let metadata = if volume.local_path().is_some() {
        tokio::time::timeout(LINK_CHECK_WAIT, volume.get_metadata(&path))
            .await
            .ok()
    } else {
        Some(volume.get_metadata(&path).await)
    };
    let entry = match metadata {
        Some(Ok(entry)) => entry,
        Some(Err(VolumeError::NotFound(_))) => {
            return Err(missed(MissToken::NotFound, "Nothing is at that path on the volume."));
        }
        Some(Err(_)) | None => {
            return Err(Box::new(FileAnswer {
                location: Some(resolved.location.clone()),
                ..FileAnswer::with_status(input, "unreadable")
            }));
        }
    };
    let answer = |status| FileAnswer {
        location: Some(resolved.location.clone()),
        ..FileAnswer::with_status(input, status)
    };
    // A link or a folder has no bytes of its own to prove.
    if entry.is_directory || entry.is_symlink {
        return Err(Box::new(answer("notAFile")));
    }
    match entry.size {
        None => Err(Box::new(answer("unreadable"))),
        Some(0) => Err(Box::new(FileAnswer {
            size: Some(0),
            size_human: Some(format_size(0)),
            ..answer("empty")
        })),
        Some(size) => Ok((resolved, Original { volume, path, size })),
    }
}

/// What a call shares across its files.
struct Run<'a> {
    facts: &'a VolumeFacts,
    areas: &'a [Area],
    runtime: &'a FsRuntime,
    stop: &'a CancellationToken,
    allowance: Allowance,
    /// Areas whose index couldn't answer, by position, with the `notSearched` reason.
    skipped: Vec<(usize, &'static str)>,
}

impl Run<'_> {
    async fn one(&mut self, input: &LocationInput) -> FileAnswer {
        if self.stop.is_cancelled() {
            return FileAnswer::with_status(input, "notReached");
        }
        let (resolved, original) = match place_original(self.facts, input).await {
            Ok(placed) => placed,
            Err(answer) => return *answer,
        };
        let mut candidates = Vec::new();
        let mut past_limit = 0u64;
        let mut unplaced = 0u64;
        for (at, area) in self.areas.iter().enumerate() {
            if self.skipped.iter().any(|(i, _)| *i == at) {
                continue;
            }
            let paths = match search_area(original.size, area).await {
                Found::Skipped(reason) => {
                    self.skipped.push((at, reason));
                    continue;
                }
                Found::Rows {
                    paths,
                    past_limit: more,
                } => {
                    past_limit += more;
                    paths
                }
            };
            for path in paths {
                match self.candidate(path, &resolved.location).await {
                    Placed::Candidate(candidate) => candidates.push(candidate),
                    Placed::Itself => {}
                    Placed::Unreadable => unplaced += 1,
                }
            }
        }
        // Another volume's copy first: that's the one "already backed up" rests on.
        candidates.sort_by_key(|c| c.location.volume_id == resolved.location.volume_id);
        let tally = confirm(&original, candidates, &mut self.allowance, self.runtime, self.stop).await;
        let copy_count = tally.copies.len();
        FileAnswer {
            location: Some(resolved.location),
            size: Some(original.size),
            size_human: Some(format_size(original.size)),
            copies: Some(tally.copies.into_iter().take(COPIES_SHOWN).collect()),
            copy_count: Some(copy_count),
            same_size_different: Some(tally.same_size_different),
            unreadable: Some(tally.unreadable + unplaced),
            not_checked: Some(tally.not_checked + past_limit),
            ..FileAnswer::with_status(input, "checked")
        }
    }

    /// An index row as a candidate: the volume that holds it now, and the reader for it.
    async fn candidate(&self, path: String, original: &Location) -> Placed {
        let input = LocationInput { volume_id: None, path };
        let Ok(resolved) = resolve(self.facts, &input) else {
            return Placed::Unreadable;
        };
        if &resolved.location == original {
            return Placed::Itself;
        }
        let Ok(app_path) = crate::commands::wire_path::read_on_volume(&resolved.location.path) else {
            return Placed::Unreadable;
        };
        match get_volume_manager()
            .resolve(&resolved.location.volume_id, &app_path)
            .await
            .volume
        {
            Some(volume) => Placed::Candidate(Candidate {
                location: resolved.location,
                volume,
                path: app_path,
            }),
            None => Placed::Unreadable,
        }
    }
}

enum Placed {
    Candidate(Candidate),
    Itself,
    Unreadable,
}

// ── The answer ────────────────────────────────────────────────────────────────

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SearchedVolume<'a> {
    volume_id: &'a str,
    name: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Answer<'a> {
    results: Vec<FileAnswer>,
    total: usize,
    returned: usize,
    truncated: bool,
    searched: Vec<SearchedVolume<'a>>,
    not_searched: Vec<NotSearched>,
    /// Why some candidates are `notChecked`: `timeBudget`, `byteBudget`, or `cancelled`.
    #[serde(skip_serializing_if = "Option::is_none")]
    stopped: Option<&'static str>,
}

fn parse_places(params: &Value, key: &str) -> Result<Option<Vec<LocationInput>>, ToolError> {
    let Some(items) = params.get(key).and_then(Value::as_array) else {
        return Ok(None);
    };
    items
        .iter()
        .map(|item| {
            LocationInput::from_params(item)
                .ok_or_else(|| ToolError::invalid_params(format!("Each '{key}' item needs a 'path'.")))
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

/// `find_copies`: prove which files elsewhere hold the same bytes.
pub async fn execute_find_copies<R: Runtime>(_app: &AppHandle<R>, ctx: &ToolCtx, params: &Value) -> ToolResult {
    let files = parse_places(params, "files")?.unwrap_or_default();
    if files.is_empty() {
        return Err(ToolError::invalid_params("Name at least one file in 'files'."));
    }
    if files.len() > MAX_FILES {
        return Err(ToolError::invalid_params(format!(
            // allowed-pluralize-noun: MAX_FILES is a constant 20, never one
            "One call proves up to {MAX_FILES} files. Split the rest into another call."
        )));
    }
    let facts = crate::location::facts::now().await;
    let (areas, mut not_searched) = match parse_places(params, "scope")?.filter(|scope| !scope.is_empty()) {
        None => areas_everywhere(&facts),
        Some(scope) => match areas_in_scope(&facts, &scope) {
            Ok(areas) => (areas, Vec::new()),
            Err(miss) => {
                let mut answer = serde_json::to_value(&*miss).map_err(|e| ToolError::internal(e.to_string()))?;
                answer["field"] = "scope".into();
                return Ok(answer);
            }
        },
    };

    let runtime = app_sync().runtime().clone();
    let stop = ctx.cancel.child_token();
    let timer = runtime.spawn({
        let stop = stop.clone();
        async move {
            tokio::time::sleep(TIME_BUDGET).await;
            stop.cancel();
        }
    });
    let mut run = Run {
        facts: &facts,
        areas: &areas,
        runtime: &runtime,
        stop: &stop,
        allowance: Allowance::new(BYTE_ALLOWANCE),
        skipped: Vec::new(),
    };
    let mut results = Vec::with_capacity(files.len());
    for file in &files {
        results.push(run.one(file).await);
    }
    timer.abort();

    let stopped = if ctx.cancel.is_cancelled() {
        Some("cancelled")
    } else if stop.is_cancelled() {
        Some("timeBudget")
    } else if run.allowance.ran_out {
        Some("byteBudget")
    } else {
        None
    };
    let mut searched = Vec::new();
    for (at, area) in areas.iter().enumerate() {
        if let Some(&(_, reason)) = run.skipped.iter().find(|(i, _)| *i == at) {
            not_searched.push(NotSearched {
                volume_id: area.index_volume_id.clone(),
                name: area.name.clone(),
                reason,
            });
        } else {
            searched.push(SearchedVolume {
                volume_id: &area.index_volume_id,
                name: &area.name,
            });
        }
    }
    let fitted = fit_to_result_budget(results);
    let answer = Answer {
        total: fitted.total,
        returned: fitted.items.len(),
        truncated: fitted.truncated,
        results: fitted.items,
        searched,
        not_searched,
        stopped,
    };
    serde_json::to_value(answer).map_err(|e| ToolError::internal(e.to_string()))
}

#[cfg(test)]
#[path = "find_copies_test.rs"]
mod tests;
