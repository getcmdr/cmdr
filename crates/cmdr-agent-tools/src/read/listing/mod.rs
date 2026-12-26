//! The `list_dir` tool, over the drive index, one live read where no index lists
//! the folder, or the index a not-connected volume left on disk.
//!
//! The location is placed ONCE by `crate::location`'s resolver, and that volume's
//! index answers: a dead mount point is a typed miss, ❌ never a second routing of
//! the path onto `root`'s index (`crates/cmdr-tools/DETAILS.md` § The location contract).
//!
//! It REUSES the shipped index query cores (`Index::list_children`, `dir_stats`,
//! `dir_stats_batch`) and never re-derives listing logic. A connected volume whose
//! index doesn't list the folder answers from one bounded readdir instead
//! (`listing/live.rs`, § The live source); nothing else here touches the disk. A
//! volume that isn't connected answers from the same cores, which read its
//! database read-only (`source: offlineIndex`). Which of those answers, across
//! every proven member of the folder's share, is `listing/readers.rs`'s call
//! ([`answer_read`]). The one thing no index query does is rank a folder's children by size,
//! so `sortBy: "size"` batches `get_dir_stats` over the subdirectories and sorts
//! here.
//!
//! **One tool, both questions.** "What's in this folder" is `sortBy: "name"`;
//! "where is my disk space going" is `sortBy: "size"`, which ranks files and
//! folders TOGETHER (a single 900 GB disk image outweighs every folder around it,
//! and a folders-only ranking would hide it). The folder's own recursive total
//! rides along in `size`, so one call answers "how big is this, and which of its
//! children explain that".
//!
//! Every result carries a typed [`Coverage`] block so the model can voice the
//! index's honesty (spec §2.4): the freshness token (`fresh` / `scanning` /
//! `stale` / `off`, only `fresh` authoritative, and only with no changes missed
//! there, `read/missed.rs`), a typed "no index" / "not in
//! index" state instead of a wrong empty listing, and each size's exact-vs-
//! lower-bound / stale / updating flags straight from `DirStats`.
//!
//! **Every number arrives already spoken.** The agent can't run a script, so each
//! raw value has a formatted twin ([`ChildEntry::size_human`],
//! [`SizeStats::recursive_size_human`], the [`VolumeBlock`] pair) and a paged
//! listing carries a [`Remainder`] for the rows it didn't show. Raw and human
//! both, never one instead of the other: the raw value is what anything
//! downstream computes with. Uncertainty rides INSIDE the string (`≥`, `~`), so a
//! quoted figure can't shed its caveat.
//!
//! A child row and the vocabulary for its size live in `listing/rows.rs`; this file
//! is the pipeline that fills them.

use cmdr_fs::byte_size::format_size;
use cmdr_sort::DirectorySortMode;
use std::sync::Arc;

use cmdr_collation::{NameCollator, NameKey};
use cmdr_fs::volume::SpaceInfo;
use cmdr_index::store::DirStats;
use cmdr_index::{Freshness, IndexStatusResponse};
use cmdr_search::translate::LocalDays;
use serde::Serialize;
use serde_json::Value;

use crate::budget::fit_to_result_budget;
use crate::ctx::{CallCtx, ToolAnswer};
use crate::host::{Host, IndexReads};
use crate::json::{self, wire};
use crate::place::{Location, LocationInput, LocationMissResult, Via, resolve};
use crate::read::inside::{self, join as join_child_path};
use crate::read::missed::MissedChanges;
use crate::tool::{Failure, Tool};

mod gate;
mod live;
mod live_miss;
mod readers;
mod request;
mod rows;
mod source;
mod stat;

#[cfg(test)]
pub(crate) use live::PrivacyGate;
pub(crate) use live::{LIVE_READ, LiveAsk, LiveMiss, Stall, answer_live, live_target, reconnects};
pub(crate) use readers::{LiveDeps, answer_read};
#[cfg(test)]
use request::{DEFAULT_LIMIT, MAX_LIMIT};
pub(crate) use request::{
    ListDirAnswer, ListDirRefusal, ListDirRequest, ListOptions, Order, Reading, SortBy, TypeFilter,
};
pub use rows::human_size;
use rows::qualified_size;
pub(crate) use rows::{ChildEntry, RowKind, SizeClaim};
use source::index_coverage;
pub(crate) use source::{Coverage, IndexReach, ListSource, coverage, offline_coverage};
pub(crate) use stat::{StatAsk, Statted, stat_places};

/// What a listing's rows are spoken and ordered in: the result budget they're fitted to, the
/// calendar their dates read on, and the collator their names rank by. All the host's, read once
/// per call.
pub(crate) struct Shaping<'a> {
    /// The most one tool result may cost, in estimated tokens.
    pub budget: usize,
    /// The user's days.
    pub days: &'a (dyn LocalDays + Send + Sync),
    /// How the panes rank names, in the language the person reads now.
    pub names: Arc<NameCollator>,
    /// Folders lead under `sortBy: "name"`, unless the person turned "folders first" off.
    pub folders_first: bool,
    /// Whether a link's row may say what the link leads to.
    pub links: LinkRows,
    /// The numbers count only what the caller was given, and the answer says so.
    pub kept_to_grant: bool,
}

/// What a link's row says about the place it leads to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LinkRows {
    /// Whether that's a folder.
    Followed,
    /// Nothing but that it's a link. For a caller with a scope: it can put a link to anywhere in a
    /// folder of its own, so a row that says "folder" would say what's there outside.
    Unfollowed,
}

impl LinkRows {
    /// What the caller of `call` may read off a link.
    pub(crate) fn for_call(call: &CallCtx) -> Self {
        match call.scope {
            Some(_) => Self::Unfollowed,
            None => Self::Followed,
        }
    }

    /// The kind of a row with these two flags.
    fn kind(self, is_directory: bool, is_symlink: bool) -> RowKind {
        match self {
            Self::Unfollowed if is_symlink => RowKind::Symlink,
            Self::Followed | Self::Unfollowed => RowKind::of(is_directory, is_symlink),
        }
    }
}

impl<'a> Shaping<'a> {
    pub(crate) fn of(host: &'a Host, call: &CallCtx) -> Self {
        Self {
            budget: host.max_result_tokens(),
            days: host.days(),
            names: host.name_collator(),
            folders_first: host.directory_sort_mode() != DirectorySortMode::MixedWithFiles,
            links: LinkRows::for_call(call),
            kept_to_grant: call.scope.is_some(),
        }
    }
}

/// A directory's recursive size totals plus the honest-size flags from `DirStats`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SizeStats {
    pub recursive_size: u64,
    /// `recursive_size`, spelled out — with `≥` (settled lower bound) or `~` (still
    /// moving) inside the string, so a quoted total can't shed its caveat.
    pub recursive_size_human: String,
    pub recursive_file_count: u64,
    pub recursive_dir_count: u64,
    /// `true` when `recursive_size` is a lower bound, not an exact total (some
    /// subtree was never fully listed).
    pub size_is_lower_bound: bool,
    /// `true` when the exact size was computed at an older volume epoch (stale).
    pub size_is_stale: bool,
    /// `true` while the indexer can still move this total: a walk is on this
    /// folder, above it, or below it (the roll-up repairs ancestors), or its own
    /// index writes are still draining. ⚠️ Both halves matter — reading only the
    /// per-folder pending flag calls a folder settled through the whole walk that
    /// is rewriting it, which is when its number is furthest from the truth.
    pub size_is_updating: bool,
    /// `true` if a descendant is a symlink (so the size may omit linked content).
    pub has_symlinks: bool,
}

impl SizeStats {
    /// `walk_moves_it` is the volume-level half of "still moving" (see
    /// [`IndexStatusResponse::walk_affects`]); `DirStats` carries the per-folder half.
    fn from_dir_stats(s: &DirStats, walk_moves_it: bool) -> Self {
        let is_updating = s.recursive_size_pending || walk_moves_it;
        Self {
            recursive_size: s.recursive_size,
            recursive_size_human: human_size(s.recursive_size, !s.recursive_size_complete, is_updating),
            recursive_file_count: s.recursive_file_count,
            recursive_dir_count: s.recursive_dir_count,
            size_is_lower_bound: !s.recursive_size_complete,
            size_is_stale: s.recursive_size_stale,
            size_is_updating: is_updating,
            has_symlinks: s.recursive_has_symlinks,
        }
    }
}

// ── list_dir ──────────────────────────────────────────────────────────────────

/// The volume the listed folder sits on, and how full it is.
///
/// Rides along on every listing because a size is only actionable next to a
/// capacity: "Downloads is 40 GB" means something different on a drive with 2 TB
/// free than on one with 8 GB. Absent space (nothing watching the volume) is
/// reported as absent, never as zero.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct VolumeBlock {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<u64>,
    /// `total_bytes`, spelled out. Present exactly when its byte counterpart is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_human: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub available_bytes: Option<u64>,
    /// `available_bytes`, spelled out. Present exactly when its byte counterpart is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub available_human: Option<String>,
}

impl VolumeBlock {
    /// Build the block from the poller's space reading, deriving the spoken forms.
    /// No space known ⇒ all four fields absent, never a zero that reads as a full
    /// disk. Storage with no ceiling omits them for the same reason: it has no
    /// capacity and no free figure, and inventing either would be worse than
    /// silence.
    pub(crate) fn new(id: String, space: Option<SpaceInfo>) -> Self {
        let total = space.and_then(|s| s.total_bytes());
        let available = space.and_then(|s| s.available_bytes());
        Self {
            id,
            total_bytes: total,
            total_human: total.map(format_size),
            available_bytes: available,
            available_human: available.map(format_size),
        }
    }
}

/// The volume a listing sits on, as it stands at the moment of the call.
///
/// One value rather than four arguments because all four answers must describe the
/// SAME volume at the SAME instant. Passed separately, `walked_roots` resolved for
/// one volume could sit beside an `enabled` read from another, and every size on
/// the page would quietly mis-report; as one value that's unrepresentable.
pub(crate) struct VolumeView {
    /// Whether this volume is indexed at all.
    pub enabled: bool,
    /// The index's freshness token, or `None` when the path resolves to no volume.
    pub freshness: Option<Freshness>,
    /// Why the index may have missed changes at the folder listed, however fresh it is.
    pub missed: Option<MissedChanges>,
    /// The part of this view the model sees: the volume's id and how full it is.
    pub block: VolumeBlock,
    /// The ground a walker holds right now, so a folder it's moving can say so.
    /// Empty means nothing is moving, which is also the answer for a volume whose
    /// status can't be read: a missing status must not invent motion.
    pub walked_roots: Vec<String>,
    /// Which copy of the index answers for it.
    pub reach: IndexReach,
}

/// What the rows this page did NOT return add up to, so a paged answer can account
/// for the whole folder without the model subtracting anything.
///
/// Present only when it can be stated truthfully; see [`remainder`] for the four
/// cases that omit it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Remainder {
    /// Children beyond this page: `total - returned`.
    pub count: usize,
    /// The folder's own recursive total minus the sizes on this page.
    pub bytes: u64,
    /// `bytes`, spelled out, carrying `~` when `is_approximate`.
    pub human: String,
    /// `true` when the folder total or any returned child is a lower bound.
    ///
    /// Deliberately NOT `is_lower_bound`: the bounds run in both directions here.
    /// An understated folder total pulls the remainder DOWN, an understated child
    /// size pushes it UP, and the two can be in play at once — so the figure is
    /// uncertain in an unknown direction, and naming one would be false precision.
    pub is_approximate: bool,
}

/// What the un-returned children add up to, or `None` when that can't be said
/// honestly. A wrong remainder is worse than none: the model would state it as
/// fact.
///
/// Omitted when:
///
/// - `count == 0` — this page is the whole folder, so there's nothing to account
///   for and a zero would only invite interpretation.
/// - Any returned child has an unknown size. It's missing from the subtraction, so
///   the difference silently absorbs it and overstates what's left.
/// - The folder has no `dir_stats` total to subtract from (caller-side: the
///   `stats` argument is `None`).
/// - A `type` filter is active. `count` would then be "folders not shown" while
///   the folder's recursive total still counts every loose file, so the pair would
///   describe two different populations in one sentence ("the other 3 folders come
///   to 40 GB", where 38 GB of it is files that were never in the running).
fn remainder(stats: &DirStats, rows: &[ChildEntry], total: usize, opts: &ListOptions) -> Option<Remainder> {
    if opts.type_filter.is_some() {
        return None;
    }
    let count = total.saturating_sub(rows.len());
    if count == 0 {
        return None;
    }
    let mut shown: u64 = 0;
    let mut is_approximate = !stats.recursive_size_complete;
    for row in rows {
        // An unknown size ends the whole remainder: `?` returns `None` from here.
        let size = row.size?;
        shown = shown.saturating_add(size);
        is_approximate |= row.size_is_lower_bound;
    }
    // Saturating: a lower-bound folder total can be smaller than the children we
    // already listed, and a negative remainder isn't a thing to report.
    let bytes = stats.recursive_size.saturating_sub(shown);
    Some(Remainder {
        count,
        bytes,
        human: qualified_size(bytes, is_approximate.then_some("~")),
        is_approximate,
    })
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListDirResult {
    /// The folder this answers for, as a `{ volumeId, path }` a next call can take, unless it
    /// says `unaddressable` (`crate::shown::shown_location`).
    #[serde(serialize_with = "crate::shown::shown_location")]
    pub location: Location,
    pub coverage: Coverage,
    /// Which volume this folder is on, with its capacity and free space.
    pub volume: VolumeBlock,
    /// This folder's own recursive totals: what "how big is this folder" asks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<SizeStats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub children: Option<Vec<ChildEntry>>,
    /// How many children matched `type`, before paging. Absent when the path isn't
    /// in the index (`children: None`) — never a wrong zero.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<usize>,
    /// `true` when `total` counts only what a capped live read kept, so the folder
    /// holds at least that many.
    #[serde(skip_serializing_if = "crate::shown::is_false")]
    pub total_is_lower_bound: bool,
    /// How many children `children` actually carries.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub returned: Option<usize>,
    /// Where this page started, so a caller can resume with `offset: offset + returned`.
    #[serde(skip_serializing_if = "crate::shown::is_zero")]
    pub offset: usize,
    /// `true` when children beyond this page exist — the caller's `limit`, the result
    /// budget, or both cut it.
    #[serde(skip_serializing_if = "crate::shown::is_false")]
    pub truncated: bool,
    /// What the children this page didn't return add up to. Absent whenever it
    /// can't be stated honestly (see [`remainder`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remainder: Option<Remainder>,
    /// The order the rows are actually in. Echoed so a model that asked for a size
    /// ranking can trust the top row is the biggest.
    pub sorted_by: &'static str,
    /// `true` on every answer under a grant, whatever is out there: folder sizes count what the caller was
    /// given, and an entry outside has neither size nor date.
    #[serde(skip_serializing_if = "crate::shown::is_false")]
    pub kept_to_grant: bool,
}

/// One page of children: the rows, and how many there were to page through.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Page {
    pub rows: Vec<ChildEntry>,
    /// Everything that matched `type`, before `offset`/`limit`.
    pub total: usize,
}

/// Order the children and cut the requested page. Pure, so the ordering rules are
/// testable without an index.
///
/// **Unknown sizes sort last in both directions.** A folder the index has no
/// `dir_stats` row for is unknown, not empty, so it must never lead a "biggest
/// first" ranking — and flipping to `asc` must not promote it either.
///
/// **Names rank the way the panes rank them** (`cmdr-collation`, so `img_9` precedes `img_10`
/// and `é` sits beside `e`), and `sortBy: "name"` puts folders first in both directions, each
/// group in the asked order, as a pane's Name column does (#2107): "the third file" is the same
/// file to the agent and to the person looking at the folder. A person who turned "folders first"
/// off (`MixedWithFiles`) gets names ranked across folders and files alike, as their pane shows.
/// Ties on size or date break on the collated name, ascending in BOTH directions (a pane keeps a
/// tied row where its name-ordered listing put it, so it reads the same); the collator ends in a
/// raw-bytes tie-break, so a page is stable and `offset` paging can't skip or repeat a row. `size` and `modified` rank folders and files
/// together, which is the question they answer.
pub(crate) fn sort_and_page(
    mut children: Vec<ChildEntry>,
    opts: &ListOptions,
    names: &NameCollator,
    folders_first: bool,
) -> Page {
    if let Some(filter) = opts.type_filter {
        children.retain(|c| match filter {
            TypeFilter::Files => !c.is_directory,
            TypeFilter::Dirs => c.is_directory,
        });
    }
    let total = children.len();
    // One key per row, so a 10,000-row folder collates each name once, not once per comparison.
    let mut keyed: Vec<(NameKey, ChildEntry)> = children
        .into_iter()
        .map(|child| (names.key(&child.name), child))
        .collect();
    keyed.sort_by(|(a_key, a), (b_key, b)| {
        // The same tie-break `NameCollator::compare` ends with, so this reads the order the panes do.
        let by_name = || {
            a_key
                .compare(b_key)
                .then_with(|| a.name.as_bytes().cmp(b.name.as_bytes()))
        };
        match opts.sort_by {
            SortBy::Name => {
                if folders_first {
                    b.is_directory.cmp(&a.is_directory)
                } else {
                    std::cmp::Ordering::Equal
                }
            }
            .then_with(|| match opts.order {
                Order::Asc => by_name(),
                Order::Desc => by_name().reverse(),
            }),
            // `compare_unknown_last` applies the direction itself (it must, to keep unknowns
            // last either way).
            SortBy::Size => compare_unknown_last(a.size, b.size, opts.order).then_with(by_name),
            SortBy::Modified => compare_unknown_last(a.modified, b.modified, opts.order).then_with(by_name),
        }
    });
    let rows = keyed
        .into_iter()
        .map(|(_, child)| child)
        .skip(opts.offset)
        .take(opts.limit)
        .collect();
    Page { rows, total }
}

/// Compare two optional keys so that `None` always sorts AFTER any `Some`,
/// whichever direction the caller asked for.
fn compare_unknown_last(a: Option<u64>, b: Option<u64>, order: Order) -> std::cmp::Ordering {
    match (a, b) {
        (Some(a), Some(b)) => match order {
            Order::Asc => a.cmp(&b),
            Order::Desc => b.cmp(&a),
        },
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    }
}

/// Shape one directory's listing. Pure over the resolved inputs, so the coverage
/// flags are testable without a live index.
///
/// A huge folder is PAGED, not shipped whole: a 20k-entry listing dwarfs any prompt
/// budget, so the page is cut again to what one tool result may carry and the counts
/// say so (`total` / `returned` / `offset` / `truncated`). The order is deterministic,
/// so "the next `limit` after `offset`" is a stable, resumable window.
pub(crate) fn build_list_dir(
    location: &Location,
    page: Option<Page>,
    stats: Option<&DirStats>,
    volume: &VolumeView,
    opts: &ListOptions,
    shaping: &Shaping<'_>,
) -> ListDirResult {
    let indexed = page.is_some();
    let total = page.as_ref().map(|p| p.total);
    let fitted = page.map(|p| fit_to_result_budget(p.rows, shaping.budget));
    let returned = fitted.as_ref().map(|f| f.items.len());
    // More exists beyond this page when the rows we're returning don't reach the end
    // of what matched — whether `limit` or the budget did the cutting.
    let truncated = match (total, returned) {
        (Some(total), Some(returned)) => opts.offset.saturating_add(returned) < total,
        _ => false,
    };
    let remainder = match (fitted.as_ref(), total, stats) {
        (Some(fitted), Some(total), Some(stats)) => remainder(stats, &fitted.items, total, opts),
        _ => None,
    };
    let path = location.path.as_str();
    ListDirResult {
        location: location.clone(),
        coverage: index_coverage(volume, indexed, shaping.days),
        volume: volume.block.clone(),
        size: stats
            .map(|s| SizeStats::from_dir_stats(s, IndexStatusResponse::walk_affects(&volume.walked_roots, path))),
        total,
        total_is_lower_bound: false,
        returned,
        offset: opts.offset,
        truncated,
        remainder,
        sorted_by: opts.sort_by.token(),
        kept_to_grant: shaping.kept_to_grant,
        children: fitted.map(|f| f.items),
    }
}

/// The `list_dir` tool.
struct ListDir;

impl Tool for ListDir {
    type Request = ListDirRequest;
    type Answer = ListDirAnswer;
    type Refusal = ListDirRefusal;

    /// An AI client's call has no turn to stop it, but dropping the request still stops a live
    /// read (`live::run_bounded`). The rows are cut to the result budget and their numbers and
    /// dates spoken here, in the pure builders (`build_list_dir`, `build_live_list_dir`), which
    /// the cells pin directly; `shape` only writes the wire.
    async fn run(
        host: &Host,
        call: &CallCtx,
        request: ListDirRequest,
    ) -> Result<ListDirAnswer, Failure<ListDirRefusal>> {
        if request.path.is_empty() {
            return Err(Failure::InvalidParam {
                field: "path",
                takes: Some("a folder path"),
            });
        }
        let opts = ListOptions::of(&request);
        // An empty `volumeId` counts as absent.
        let input = LocationInput {
            volume_id: request.volume_id.filter(|id| !id.is_empty()),
            path: request.path,
        };
        let Some(facts) = inside::volume_facts(host, call).await else {
            return Err(Failure::Unavailable("volume facts"));
        };
        let resolved = match resolve(&facts, &input) {
            Ok(resolved) => resolved,
            Err(miss) => return Ok(ListDirAnswer::of(Reading::Missed(LocationMissResult::from(miss)))),
        };
        answer_read(host, &facts, &resolved, &opts, LiveDeps { call, cfg: LIVE_READ }).await
    }

    fn shape(answer: ListDirAnswer, _budget: usize) -> Value {
        let mut value = match &answer.reading {
            Reading::Listed(listing) => wire(listing.as_ref()),
            Reading::Missed(miss) => wire(miss),
        };
        if let (Some(asked), Some(object)) = (answer.via, value.as_object_mut()) {
            object.insert("via".to_string(), wire(&Via { volume_id: asked }));
        }
        value
    }
}

/// The handler fn: decode, run, shape.
pub async fn list_dir(host: &Host, call: &CallCtx, params: &Value) -> ToolAnswer {
    json::run::<ListDir>(host, call, params).await
}

/// `list_dir`'s derived input schema.
pub(crate) fn list_dir_schema() -> Value {
    json::schema_of::<ListDirRequest>()
}

/// Shape a folder the index lists: its rows, its own totals, and each child
/// folder's recursive size, all from `index_id`.
fn answer_from_index(
    index: &dyn IndexReads,
    shaping: &Shaping<'_>,
    location: &Location,
    index_id: &str,
    rows: &[cmdr_index::store::EntryRow],
    volume: &VolumeView,
    opts: &ListOptions,
) -> Result<Reading, Failure<ListDirRefusal>> {
    let stats = index.dir_stats(index_id, &location.path).map_err(Failure::internal)?;
    let children: Vec<ChildEntry> = rows.iter().map(|row| child_from_row(row, shaping)).collect();
    let folder = IndexedFolder {
        index,
        index_id,
        path: &location.path,
    };
    let page = page_with_folder_sizes(
        &folder,
        children,
        opts,
        &volume.walked_roots,
        &shaping.names,
        shaping.folders_first,
    )?;
    Ok(Reading::Listed(Box::new(build_list_dir(
        location,
        Some(page),
        stats.as_ref(),
        volume,
        opts,
        shaping,
    ))))
}

/// The listed folder as the index knows it: which index holds its rows, and its
/// app path. One value, so a child's size can't be asked of a different index
/// than the one that listed it.
struct IndexedFolder<'a> {
    index: &'a dyn IndexReads,
    index_id: &'a str,
    path: &'a str,
}

/// Page the children, giving every folder row the recursive size that makes it
/// comparable with a file.
///
/// The order of the two steps is the whole trick. Ranking BY size needs every
/// folder's size before the sort, so the batch runs over the whole folder; any
/// other order pages first and enriches only the rows that survived, which keeps a
/// browse of a 20k-entry folder to one small batch. Same rows either way — only the
/// number of `dir_stats` lookups differs.
fn page_with_folder_sizes(
    folder: &IndexedFolder<'_>,
    children: Vec<ChildEntry>,
    opts: &ListOptions,
    walked_roots: &[String],
    names: &NameCollator,
    folders_first: bool,
) -> Result<Page, Failure<ListDirRefusal>> {
    if opts.sort_by == SortBy::Size {
        let children = with_folder_sizes(folder, children, walked_roots)?;
        return Ok(sort_and_page(children, opts, names, folders_first));
    }
    let page = sort_and_page(children, opts, names, folders_first);
    Ok(Page {
        rows: with_folder_sizes(folder, page.rows, walked_roots)?,
        total: page.total,
    })
}

/// Replace each folder row's own inode size with its recursive total from
/// `dir_stats`, flagging the ones that are lower bounds and the ones still moving.
/// Files pass through untouched; a folder with no stats row keeps `size: None`
/// (unknown, never zero).
///
/// The walk test is PER CHILD, not inherited from the listed folder: a walker deep
/// inside one child moves that child and the folder above it, and leaves its
/// siblings settled.
fn with_folder_sizes(
    folder: &IndexedFolder<'_>,
    mut children: Vec<ChildEntry>,
    walked_roots: &[String],
) -> Result<Vec<ChildEntry>, Failure<ListDirRefusal>> {
    let dir_indices: Vec<usize> = children
        .iter()
        .enumerate()
        .filter(|(_, c)| c.kind() == RowKind::Folder)
        .map(|(i, _)| i)
        .collect();
    if dir_indices.is_empty() {
        return Ok(children);
    }
    let paths: Vec<String> = dir_indices
        .iter()
        .map(|&i| join_child_path(folder.path, &children[i].name))
        .collect();
    let stats = folder
        .index
        .dir_stats_batch(folder.index_id, &paths)
        .map_err(Failure::internal)?;
    for ((&i, stats), child_path) in dir_indices.iter().zip(stats).zip(&paths) {
        match stats {
            Some(stats) => children[i].set_size(SizeClaim {
                bytes: Some(stats.recursive_size),
                is_lower_bound: !stats.recursive_size_complete,
                is_updating: stats.recursive_size_pending
                    || IndexStatusResponse::walk_affects(walked_roots, child_path),
            }),
            // No stats row: the index knows the folder but not its total. Say
            // nothing rather than pass its inode size off as a total.
            None => children[i].set_size(SizeClaim::unknown()),
        }
    }
    Ok(children)
}

// ── Shared helpers ────────────────────────────────────────────────────────────

/// Map an index `EntryRow` into the model-facing child shape. Typed against the
/// row's fields. A folder's `size` starts as its own logical size and is replaced
/// by the recursive total in [`with_folder_sizes`]; a file's is already final.
fn child_from_row(row: &cmdr_index::store::EntryRow, shaping: &Shaping<'_>) -> ChildEntry {
    // The claim starts EXACT: this is the row's own inode size, which is settled and
    // complete. A folder's recursive total, and the caveats that come with it,
    // arrives in `with_folder_sizes`.
    ChildEntry::new(
        row.name.clone(),
        shaping.links.kind(row.is_directory, row.is_symlink),
        SizeClaim::exact(row.logical_size),
        row.modified_at,
        shaping.days,
    )
}

#[cfg(test)]
mod live_shape_tests;
#[cfg(test)]
mod order_tests;
#[cfg(test)]
mod tests;
