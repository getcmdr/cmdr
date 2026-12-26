//! `folder_sizes`: how big each of several files and folders is, with the coverage each size
//! earned. The question "how big are these?" asked of many places at once, where `list_dir` asks
//! "what's in this one folder?".
//!
//! **Where a size comes from**, per path, in `list_dir`'s own order (the location contract's
//! readers, `read/listing/readers.rs`):
//!
//! 1. a LIVE index's row for the path: a folder's recursive total (`dir_stats`) or a file's size;
//! 2. one bounded live stat of a connected volume, for a path the index holds no row for (or a
//!    file whose row records no size): a file's size. A folder is never measured live;
//! 3. the freshest index a not-connected volume left on disk, dated.
//!
//! ❌ **No live recursive walk, and no wrong zero.** A folder the index doesn't cover has no
//! size, and says so (`sizeUnknown`); a link earns no total (following one could leave the tree
//! or loop); an unreadable path is a typed miss. Every size carries its caveats in the string
//! itself (`≥`, `~`), as `list_dir`'s do, and the answer counts the rows that have none.
//!
//! ❗ Pinned by the app's golden cells (`apps/desktop/src-tauri/src/tool_cells/tests/folder_sizes_golden_tests.rs`).

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use cmdr_fs::volume::app_paths::path_is_under;
use cmdr_index::store::EntryRow;
use cmdr_index::{Freshness, IndexStatusResponse};
use cmdr_search::translate::LocalDays;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::inside;
use super::listing::{
    Coverage, LIVE_READ, ListSource, LiveMiss, RowKind, SizeClaim, Stall, StatAsk, Statted, coverage, human_size,
    live_target, offline_coverage, reconnects, stat_places,
};
use crate::budget::fit_to_result_budget;
use crate::ctx::{CallCtx, ToolAnswer};
use crate::host::{Host, IndexReads, IndexVolumeFact};
use crate::index_status::status_token;
use crate::json::{self, wire};
use crate::path_fields::ReadPathText;
use crate::place::{
    Location, LocationInput, LocationMissResult, ResolvedLocation, Via, VolumeFacts, resolve, volume_not_connected,
};
use crate::tool::{Failure, NoRefusal, Tool};

/// The most paths one call sizes: the house cap `inspect_file`, `image_facts`, and
/// `list_pane_files` use.
const MAX_PATHS: usize = 200;

/// `folder_sizes`'s request.
#[derive(Deserialize, JsonSchema, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct FolderSizesRequest {
    /// Files and folders to size: absolute or ~-relative, 1 to 200. A folder's size is its recursive total from the drive index; Cmdr never walks a folder live to measure it. Relay each row's coverage and any qualified size (≥, ~), never a bare number.
    #[schemars(length(min = 1, max = MAX_PATHS))]
    pub(crate) paths: Vec<ReadPathText>,
    /// From list_volumes or a result's location; omit for paths on connected volumes.
    pub(crate) volume_id: Option<String>,
}

/// Why a row carries no size. Each is a different thing to tell the user, so each is a token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Why {
    /// A folder the drive index doesn't cover. Cmdr doesn't walk it live to measure it.
    NotIndexed,
    /// A folder the index holds, with no total recorded for it, or none counted into it yet.
    NoTotal,
    /// A link: it has no size of its own to report, and following it could leave the tree.
    Link,
    /// A file whose size no source states.
    NoSizeRecorded,
}

impl Why {
    /// The sentence a model reads beside the token.
    fn detail(self) -> &'static str {
        match self {
            Why::NotIndexed => {
                "The drive index doesn't cover this folder, so it has no size, and Cmdr doesn't walk a folder live to measure it. Say it's unknown, never zero."
            }
            Why::NoTotal => {
                "The index holds this folder but has counted nothing under it yet. Say it's unknown, never zero."
            }
            Why::Link => {
                "This is a link, and a link has no size of its own to report. Ask for its target to size that."
            }
            Why::NoSizeRecorded => "No size is recorded for this file. Say it's unknown, never zero.",
        }
    }
}

/// A folder's counts, from the index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Counts {
    files: u64,
    folders: u64,
}

/// One path that resolved and was read: what it is, the size it earned (or why none), and the
/// coverage behind it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Found {
    location: Location,
    kind: RowKind,
    size: SizeClaim,
    /// `true` when the total was computed at an older volume epoch.
    stale: bool,
    counts: Option<Counts>,
    /// Set exactly when `size.bytes` is `None`.
    why: Option<Why>,
    coverage: Coverage,
    /// The volume asked, when a sibling of its share answered.
    via: Option<String>,
}

impl Found {
    /// A file the index lists with no size: worth one live stat where the volume is connected.
    fn wants_stat(&self) -> bool {
        self.kind == RowKind::File && self.size.bytes.is_none()
    }
}

/// One answered path, in the order asked.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Row {
    /// The path resolved and was read.
    Found(Box<Found>),
    /// Nothing to size there, and why: a miss is an answer.
    Missed(Box<LocationMissResult>),
}

/// `folder_sizes`'s answer: one row per path asked, in order.
#[derive(Debug)]
pub(crate) struct FolderSizesAnswer {
    rows: Vec<Row>,
    /// The caller works under a grant, so the totals count what it was given.
    kept_to_grant: bool,
}

/// What one path waits on after the index has been asked.
enum Pending {
    Done(Row),
    /// Needs one live stat on `reader`'s volume. `fallback` is the index's row, kept when the
    /// stat has nothing better to say.
    Stat {
        reader: Box<ResolvedLocation>,
        status: IndexVolumeFact,
        fallback: Option<Box<Found>>,
    },
}

/// The `folder_sizes` tool.
struct FolderSizes;

impl Tool for FolderSizes {
    type Request = FolderSizesRequest;
    type Answer = FolderSizesAnswer;
    type Refusal = NoRefusal;

    async fn run(
        host: &Host,
        call: &CallCtx,
        request: FolderSizesRequest,
    ) -> Result<FolderSizesAnswer, Failure<NoRefusal>> {
        let paths: Vec<String> = request.paths.into_iter().map(|path| path.0).collect();
        if paths.is_empty() || paths.len() > MAX_PATHS || paths.iter().any(String::is_empty) {
            return Err(Failure::InvalidParam {
                field: "paths",
                takes: Some("1 to 200 paths, none empty"),
            });
        }
        let volume_id = request.volume_id.filter(|id| !id.is_empty());
        let Some(facts) = inside::volume_facts(host, call).await else {
            return Err(Failure::Unavailable("volume facts"));
        };
        let Some(index) = inside::index_reads(host, call) else {
            return Err(Failure::Unavailable("drive index"));
        };
        // Up to 400 index reads: off the async thread, on the host's blocking pool.
        let (index, days, facts_for_reads) = (index, host.days_arc(), facts.clone());
        let pending = host
            .runtime()
            .spawn_blocking(move || -> Result<Vec<Pending>, Failure<NoRefusal>> {
                let mut walked = HashMap::new();
                let mut pending: Vec<Pending> = Vec::with_capacity(paths.len());
                for path in paths {
                    let input = LocationInput {
                        volume_id: volume_id.clone(),
                        path,
                    };
                    pending.push(match resolve(&facts_for_reads, &input) {
                        Ok(resolved) => {
                            size_from_index(index.as_ref(), &facts_for_reads, &resolved, days.as_ref(), &mut walked)?
                        }
                        Err(miss) => Pending::Done(Row::Missed(Box::new(LocationMissResult::from(miss)))),
                    });
                }
                Ok(pending)
            })
            .await
            .map_err(Failure::internal)??;
        let rows = finish_with_stats(host, call, &facts, pending).await?;
        Ok(FolderSizesAnswer {
            rows,
            kept_to_grant: call.scope.is_some(),
        })
    }

    fn shape(answer: FolderSizesAnswer, budget: usize) -> Value {
        let asked = answer.rows.len();
        let fitted = fit_to_result_budget(answer.rows.iter().map(row_wire).collect::<Vec<_>>(), budget);
        let shown = &answer.rows[..fitted.items.len()];
        let (mut sized, mut combined) = (0usize, SizeClaim::exact(Some(0)));
        let (mut overlaps, mut soft) = (false, false);
        let founds: Vec<&Found> = shown
            .iter()
            .filter_map(|row| match row {
                Row::Found(found) => Some(found.as_ref()),
                Row::Missed(_) => None,
            })
            .filter(|found| found.size.bytes.is_some())
            .collect();
        for (at, found) in founds.iter().enumerate() {
            sized += 1;
            // A path asked twice, or inside another path asked, is already in that one's total.
            let counted_already = founds.iter().enumerate().any(|(other_at, other)| {
                other_at != at
                    && other.location.volume_id == found.location.volume_id
                    && (other.location.path == found.location.path && other_at < at
                        || other.location.path != found.location.path
                            && path_is_under(&found.location.path, &other.location.path)
                            && other.kind == RowKind::Folder)
            });
            if counted_already {
                overlaps = true;
                continue;
            }
            combined.bytes = Some(
                combined
                    .bytes
                    .unwrap_or(0)
                    .saturating_add(found.size.bytes.unwrap_or(0)),
            );
            combined.is_lower_bound |= found.size.is_lower_bound;
            combined.is_updating |= found.size.is_updating;
            // A stale total or a drive's stored index may have moved since: direction unknown.
            if found.stale || found.coverage.source == ListSource::OfflineIndex {
                soft = true;
            }
        }
        combined.is_updating |= soft;
        let unknown = shown.len() - sized;
        // A sum over rows that include unknowns, or that the budget cut, is a floor.
        combined.is_lower_bound |= unknown > 0 || fitted.truncated;
        let combined_note = match (overlaps, soft) {
            (true, true) => Some(
                "Paths that repeat or sit inside another path asked count once. Some figures are stale or from a drive's stored index.",
            ),
            (true, false) => Some("Paths that repeat or sit inside another path asked count once."),
            (false, true) => Some("Some figures are stale or from a drive's stored index."),
            (false, false) => None,
        };
        let combined = (asked > 1 && sized > 0).then_some(combined);
        wire(&Wire {
            asked,
            returned: fitted.items.len(),
            truncated: fitted.truncated,
            sized,
            unknown,
            combined: combined.and_then(|claim| claim.bytes),
            combined_human: combined.and_then(|claim| {
                claim
                    .bytes
                    .map(|bytes| human_size(bytes, claim.is_lower_bound, claim.is_updating))
            }),
            combined_note: combined_note.filter(|_| combined.is_some()),
            note: fitted.truncated.then(|| {
                format!(
                    "The result budget cut this answer short: it reaches path {} of {asked}. Ask again with the rest.",
                    fitted.items.len()
                )
            }),
            kept_to_grant: answer.kept_to_grant,
            rows: fitted.items,
        })
    }
}

/// The handler fn: decode, run, shape.
pub async fn folder_sizes(host: &Host, call: &CallCtx, params: &Value) -> ToolAnswer {
    json::run::<FolderSizes>(host, call, params).await
}

// ── The index ─────────────────────────────────────────────────────────────────

/// Ask the index about one resolved path, across every member of its share, in `list_dir`'s
/// order: a live index's row, else a live stat is due, else the freshest stored index.
fn size_from_index(
    index: &dyn IndexReads,
    facts: &VolumeFacts,
    resolved: &ResolvedLocation,
    days: &dyn LocalDays,
    walked: &mut HashMap<String, Vec<String>>,
) -> Result<Pending, Failure<NoRefusal>> {
    let readers = facts.readers(resolved);
    for reader in readers.iter().filter(|r| r.live) {
        let index_id = reader.index.volume_id.as_str();
        let status = index.volume_status(index_id);
        let roots = walked
            .entry(index_id.to_string())
            .or_insert_with(|| index.walked_roots(index_id));
        let missed = status.missed_on(Some(std::slice::from_ref(&reader.location.path)));
        let covered = coverage(status.enabled, status.freshness, true, missed);
        if let Some(found) = read_entry(index, reader, index_id, roots, covered)? {
            return Ok(if found.wants_stat() {
                Pending::Stat {
                    reader: Box::new(reader.clone()),
                    status,
                    fallback: Some(Box::new(found)),
                }
            } else {
                Pending::Done(Row::Found(Box::new(found)))
            });
        }
    }
    if let Some(reader) = readers.iter().find(|r| r.live) {
        return Ok(Pending::Stat {
            status: index.volume_status(&reader.index.volume_id),
            reader: Box::new(reader.clone()),
            fallback: None,
        });
    }
    // Freshest first; stable, so the volume asked wins a tie.
    let mut offline: Vec<&ResolvedLocation> = readers.iter().filter(|r| r.index.stored).collect();
    offline.sort_by_key(|r| std::cmp::Reverse(r.index.stored_as_of));
    for reader in offline {
        let covered = offline_coverage(&reader.name, reader.index.stored_as_of, days);
        // No walk runs on a volume with no instance, so nothing moves.
        if let Some(found) = read_entry(index, reader, &reader.index.volume_id, &[], covered)? {
            return Ok(Pending::Done(Row::Found(Box::new(found))));
        }
    }
    Ok(Pending::Done(Row::Missed(Box::new(volume_not_connected(
        facts, resolved,
    )))))
}

/// What `index_id`'s index says about `reader`'s path, or `None` when it holds no row for it.
/// A link earns no total, and a folder only the total the index states.
fn read_entry(
    index: &dyn IndexReads,
    reader: &ResolvedLocation,
    index_id: &str,
    walked_roots: &[String],
    covered: Coverage,
) -> Result<Option<Found>, Failure<NoRefusal>> {
    let path = reader.location.path.as_str();
    let Some(row) = index.entry(index_id, path).map_err(Failure::internal)? else {
        return Ok(None);
    };
    let kind = RowKind::of(row.is_directory, row.is_symlink);
    let found = |size: SizeClaim, why: Option<Why>| Found {
        location: reader.location.clone(),
        kind,
        size,
        stale: false,
        counts: None,
        why,
        coverage: covered.clone(),
        via: reader.via.clone(),
    };
    Ok(Some(match kind {
        RowKind::Symlink | RowKind::SymlinkToFile | RowKind::SymlinkToFolder => {
            found(SizeClaim::unknown(), Some(Why::Link))
        }
        RowKind::File => file_row(&row, found),
        RowKind::Folder => match index.dir_stats(index_id, path).map_err(Failure::internal)? {
            // A total nothing has counted into yet (a walk still on its way): "at least 0 B" and
            // "0 files" would read as an empty folder, so it's unknown.
            Some(stats)
                if !stats.recursive_size_complete
                    && stats.recursive_size == 0
                    && stats.recursive_file_count == 0
                    && stats.recursive_dir_count == 0 =>
            {
                found(SizeClaim::unknown(), Some(Why::NoTotal))
            }
            Some(stats) => Found {
                size: SizeClaim {
                    bytes: Some(stats.recursive_size),
                    is_lower_bound: !stats.recursive_size_complete,
                    is_updating: stats.recursive_size_pending || IndexStatusResponse::walk_affects(walked_roots, path),
                },
                stale: stats.recursive_size_stale,
                counts: Some(Counts {
                    files: stats.recursive_file_count,
                    folders: stats.recursive_dir_count,
                }),
                ..found(SizeClaim::unknown(), None)
            },
            None => found(SizeClaim::unknown(), Some(Why::NoTotal)),
        },
    }))
}

/// A file's row: its size when the index recorded one.
fn file_row(row: &EntryRow, found: impl Fn(SizeClaim, Option<Why>) -> Found) -> Found {
    match row.logical_size {
        Some(bytes) => found(SizeClaim::exact(Some(bytes)), None),
        None => found(SizeClaim::unknown(), Some(Why::NoSizeRecorded)),
    }
}

// ── The live stat ─────────────────────────────────────────────────────────────

/// Answer every path still waiting on a stat: one bounded pass per volume, in a stable order.
async fn finish_with_stats(
    host: &Host,
    call: &CallCtx,
    facts: &VolumeFacts,
    pending: Vec<Pending>,
) -> Result<Vec<Row>, Failure<NoRefusal>> {
    let mut by_volume: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (slot, wait) in pending.iter().enumerate() {
        if let Pending::Stat { reader, .. } = wait {
            by_volume
                .entry(reader.location.volume_id.clone())
                .or_default()
                .push(slot);
        }
    }
    let mut stats: HashMap<usize, Statted> = HashMap::new();
    for (volume_id, slots) in by_volume {
        let (Some(listing), Some(index), Some(policy)) = (host.live_listing(), host.index_reads(), host.disk_access())
        else {
            // A host that can't read live still answers what its index held; the rest is a miss.
            for slot in slots {
                stats.insert(slot, Statted::Missed(LiveMiss::Unreachable(Stall::Failed)));
            }
            continue;
        };
        let paths: Vec<String> = slots
            .iter()
            .filter_map(|&slot| match &pending[slot] {
                Pending::Stat { reader, .. } => Some(reader.location.path.clone()),
                Pending::Done(_) => None,
            })
            .collect();
        let first = slots.first().and_then(|&slot| match &pending[slot] {
            Pending::Stat { reader, .. } => Some(reader),
            Pending::Done(_) => None,
        });
        let (Some(reader), Some(volume)) = (first, listing.volume(&volume_id)) else {
            // The volume left since the facts were read.
            for slot in slots {
                stats.insert(slot, Statted::Missed(LiveMiss::Unreachable(Stall::Failed)));
            }
            continue;
        };
        let answers = stat_places(
            host.runtime(),
            StatAsk {
                volume,
                volume_id: volume_id.clone(),
                target: live_target(facts, reader, index, &call.walked),
                paths,
                policy: Arc::clone(policy),
            },
            &call.cancel,
            LIVE_READ,
        )
        .await;
        stats.extend(slots.into_iter().zip(answers));
    }
    Ok(pending
        .into_iter()
        .enumerate()
        .map(|(slot, wait)| match wait {
            Pending::Done(row) => row,
            Pending::Stat {
                reader,
                status,
                fallback,
            } => {
                let stat = stats.remove(&slot);
                row_from_stat(facts, &reader, status, fallback.map(|found| *found), stat)
            }
        })
        .collect())
}

/// A path's row once its stat is in.
fn row_from_stat(
    facts: &VolumeFacts,
    reader: &ResolvedLocation,
    status: IndexVolumeFact,
    fallback: Option<Found>,
    stat: Option<Statted>,
) -> Row {
    let location = &reader.location;
    let had_row = fallback.is_some();
    // A stat that couldn't run (busy, out of time, gone) leaves the index's row standing.
    if matches!(stat, Some(Statted::Missed(LiveMiss::Unreachable(_))))
        && let Some(found) = fallback
    {
        return Row::Found(Box::new(found));
    }
    let (kind, size) = match stat {
        Some(Statted::Found { kind, size }) => (kind, size),
        Some(Statted::Missed(miss)) => {
            return Row::Missed(Box::new(miss.into_result(
                location,
                &reader.name,
                reconnects(facts, &location.volume_id),
            )));
        }
        // Not reached: every waiting path is stat'ed.
        None => {
            return fallback.map_or_else(
                || Row::Missed(Box::new(volume_not_connected(facts, reader))),
                |found| Row::Found(Box::new(found)),
            );
        }
    };
    let live = |kind: RowKind, claim: SizeClaim, why: Option<Why>| Found {
        location: location.clone(),
        kind,
        size: claim,
        stale: false,
        counts: None,
        why,
        coverage: live_stat_coverage(status.enabled, status.freshness, claim.bytes.is_some(), had_row),
        via: reader.via.clone(),
    };
    Row::Found(Box::new(match kind {
        RowKind::Symlink | RowKind::SymlinkToFile | RowKind::SymlinkToFolder => {
            live(kind, SizeClaim::unknown(), Some(Why::Link))
        }
        RowKind::Folder => live(kind, SizeClaim::unknown(), Some(Why::NotIndexed)),
        RowKind::File => match size {
            Some(bytes) => live(kind, SizeClaim::exact(Some(bytes)), None),
            // The index's row stands when the volume states nothing more.
            None => fallback.unwrap_or_else(|| live(kind, SizeClaim::unknown(), Some(Why::NoSizeRecorded))),
        },
    }))
}

/// The coverage of a size read live just now: authoritative when a size was stated.
fn live_stat_coverage(enabled: bool, freshness: Option<Freshness>, sized: bool, had_row: bool) -> Coverage {
    Coverage {
        source: ListSource::Live,
        index_status: status_token(enabled, freshness).to_string(),
        authoritative: sized,
        as_of: None,
        note: Some(
            if had_row {
                "Read live just now: the drive index has a row for this path but no size in it."
            } else {
                "Read live just now, because the drive index holds no row for this path."
            }
            .to_string(),
        ),
    }
}

// ── The wire ──────────────────────────────────────────────────────────────────

/// The whole answer on the wire.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Wire<'a> {
    asked: usize,
    returned: usize,
    #[serde(skip_serializing_if = "crate::shown::is_false")]
    truncated: bool,
    /// Rows (of those shown) with a size.
    sized: usize,
    /// Rows (of those shown) with none: unknown folders, links, and misses.
    unknown: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    combined: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    combined_human: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    combined_note: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
    /// `true` on every answer under a grant: a folder's total counts what the caller was given.
    #[serde(skip_serializing_if = "crate::shown::is_false")]
    kept_to_grant: bool,
    rows: Vec<RowWire<'a>>,
}

/// One row on the wire: the size's spoken twin and the unknown's reason beside the raw values.
#[derive(Serialize)]
#[serde(untagged)]
enum RowWire<'a> {
    Found(FoundWire<'a>),
    Missed(&'a LocationMissResult),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FoundWire<'a> {
    #[serde(serialize_with = "crate::shown::shown_location")]
    location: &'a Location,
    kind: RowKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    size: Option<u64>,
    /// `size`, spelled out, with `≥` or `~` inside the string.
    #[serde(skip_serializing_if = "Option::is_none")]
    size_human: Option<String>,
    #[serde(skip_serializing_if = "crate::shown::is_false")]
    size_is_lower_bound: bool,
    #[serde(skip_serializing_if = "crate::shown::is_false")]
    size_is_updating: bool,
    #[serde(skip_serializing_if = "crate::shown::is_false")]
    size_is_stale: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    file_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    folder_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    size_unknown: Option<Unknown>,
    coverage: &'a Coverage,
    #[serde(skip_serializing_if = "Option::is_none")]
    via: Option<Via>,
}

#[derive(Serialize)]
struct Unknown {
    why: Why,
    detail: &'static str,
}

fn row_wire(row: &Row) -> RowWire<'_> {
    match row {
        Row::Missed(miss) => RowWire::Missed(miss),
        Row::Found(found) => RowWire::Found(FoundWire {
            location: &found.location,
            kind: found.kind,
            size: found.size.bytes,
            size_human: found
                .size
                .bytes
                .map(|bytes| human_size(bytes, found.size.is_lower_bound, found.size.is_updating)),
            size_is_lower_bound: found.size.bytes.is_some() && found.size.is_lower_bound,
            size_is_updating: found.size.bytes.is_some() && found.size.is_updating,
            size_is_stale: found.stale,
            file_count: found.counts.map(|c| c.files),
            folder_count: found.counts.map(|c| c.folders),
            size_unknown: found.why.map(|why| Unknown {
                why,
                detail: why.detail(),
            }),
            coverage: &found.coverage,
            via: found.via.clone().map(|volume_id| Via { volume_id }),
        }),
    }
}

#[cfg(test)]
mod tests;
