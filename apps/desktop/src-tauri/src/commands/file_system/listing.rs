//! Tauri commands for directory listing and virtual-scroll API.

use crate::listing_host::listings;
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::entry::{FileEntry, TagRef};
use cmdr_listing::{
    CompareDirectoriesError, CompareDirectoriesMode, CompareDirectoriesResult, DeleteSelection, DirectorySortMode,
    FuzzyJumpError, ListingId, ListingLookupError, ListingRequest, ListingStats, ListingTag, ListingWants,
    NameFilterResult, OnNoMatch, PaneFilter, PaneMarks, PaneSelection, ResortResult, RowBeside, RowSpan,
    SelectionSnapshot, SortColumn, SortOrder,
};
use serde::{Deserialize, Serialize};
use tokio::time::Duration;

use crate::font_metrics::brief_columns::compute_brief_column_text_widths;
use crate::listing_index_sizes::count::{CountFolderSizesError, FolderSizeCountOutcome};
use crate::volume_registry::get_volume_manager;
use cmdr_brief_columns::{BriefColumnWidths, BriefColumnsError, BriefColumnsIpcError, BriefColumnsQuery};
use cmdr_fs::deadline::{TimedOut, blocking_typed_result_with_timeout, io_budget, timeout_detached_typed};
use cmdr_fs::volume::{VolumeId, WatchCoverage, root_volume_id_ref};

use super::expand_tilde;

/// Status of a streaming directory listing
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "status")]
pub enum ListingStatus {
    Loading,
    Ready,
    Cancelled,
    Error { message: String },
}

/// Result of starting a streaming directory listing
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StreamingListingStartResult {
    pub listing_id: String,
    /// Always `Loading`.
    pub status: ListingStatus,
}

/// Reads macOS Finder tags for the given paths and patches them into the cached
/// listing, emitting a coalesced `directory-diff` so the panes show the colored
/// dots. The frontend calls this for the VISIBLE range (and a background sweep
/// backfills the rest): a `getxattr` per path (~15 µs) is too costly to run
/// inline over a 100k-directory listing, so tag loading is deferred off the hot
/// path. Safe on any volume — a `getxattr` on a non-local or tagless path simply
/// yields no tags — and timeout-guarded so a hung mount can't stall the IPC thread.
#[tauri::command]
#[specta::specta]
pub async fn enrich_tags(listing_id: String, paths: Vec<String>) -> TimedOut<()> {
    crate::file_system::tags_io::enrich_listing(ListingId::from_wire(listing_id), paths).await
}

/// One row's Finder tags, as they are on disk.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RowTags {
    pub path: String,
    pub tags: Vec<TagRef>,
}

/// Reads the Finder tags of `paths` on `volume_id`, for rows no listing holds (a search results
/// pane, after `tags-may-have-changed`). A path whose tags couldn't be read is left out, ❌ never
/// answered as untagged. `timed_out` answers no rows.
#[tauri::command]
#[specta::specta]
pub async fn read_tags(volume_id: String, paths: Vec<String>) -> TimedOut<Vec<RowTags>> {
    let volume_id = VolumeId::from_wire(volume_id);
    let state = get_volume_manager()
        .get(&volume_id)
        .and_then(|volume| volume.connection_state());
    let work = async move { Ok::<_, ()>(crate::file_system::tags_io::read_chunk(&volume_id, paths).await) };
    match timeout_detached_typed(io_budget(state, Duration::from_secs(2)), || (), |_| (), work).await {
        Ok(rows) => TimedOut {
            data: rows.into_iter().map(|(path, tags)| RowTags { path, tags }).collect(),
            timed_out: false,
        },
        Err(()) => TimedOut {
            data: Vec::new(),
            timed_out: true,
        },
    }
}

/// Asks macOS which of the given VISIBLE paths of `listing_id` are packages the
/// package list doesn't know (`Logo.sketchbundle`), and patches the answers into
/// the cached listing, emitting a `directory-diff` only for rows that changed.
/// The frontend calls this after each visible-range fetch, like `enrich_tags`.
/// Paths the list already answers, a non-local volume, Linux, and the pending
/// FDA gate all make it a no-op. `timed_out` means this range keeps the list's
/// answer.
#[tauri::command]
#[specta::specta]
pub async fn enrich_packages(listing_id: String, paths: Vec<String>) -> TimedOut<()> {
    let timed_out = crate::file_system::packages::enrich(ListingId::from_wire(listing_id), paths).await;
    TimedOut { data: (), timed_out }
}

/// Toggles a Finder color tag (`color` 1..=7) across `paths`, then patches the
/// resulting tags into the cached listing so the panes re-render immediately.
///
/// Read-modify-write that PRESERVES every other tag on each file (see
/// `tags::toggle_colors` for the multi-file all-have/some-have semantics). The
/// frontend supplies `listing_id` so the cache refresh targets the right pane; an
/// empty / unknown id still writes to disk but skips the in-place refresh (the dots
/// then update on the next visible-range enrich). Files whose existing tags couldn't
/// be read are left alone and reported through `tags-skipped`. Off macOS this is a
/// no-op.
#[tauri::command]
#[specta::specta]
pub async fn toggle_tags(app: tauri::AppHandle, listing_id: String, paths: Vec<String>, color: u8) -> TimedOut<()> {
    crate::file_system::tags_io::toggle_for_command(ListingId::from_wire(listing_id), paths, color, move |skipped| {
        crate::file_system::tool_wiring::tags::report_skips(&app, skipped);
    })
    .await
}

// ============================================================================
// On-demand virtual scrolling API
// ============================================================================

/// Returns immediately; reads in background.
/// Emits listing-progress, listing-complete, listing-error, listing-cancelled.
#[tauri::command]
#[specta::specta]
#[allow(clippy::too_many_arguments, reason = "Tauri commands require top-level arguments")]
pub async fn list_directory_start_streaming(
    volume_id: String,
    path: String,
    include_hidden: bool,
    sort_by: SortColumn,
    sort_order: SortOrder,
    directory_sort_mode: Option<DirectorySortMode>,
    listing_id: String,
    wants: Option<ListingWants>,
) -> Result<StreamingListingStartResult, String> {
    let volume_id = VolumeId::from_wire(volume_id);
    // Foreground activity: the user navigated THIS volume. Attributing it is what
    // lets the NAS index scan and SMB transfers back off for the share the user is
    // actually browsing, without a local navigation slowing an unrelated share.
    crate::priority::foreground::note_foreground_activity_on(&volume_id);
    // A pane on an SMB share macOS mounted, and Cmdr hasn't upgraded yet, tries the
    // direct connection in the background. Returns at once (issue #123).
    cmdr_network::smb_pane_upgrade::upgrade_on_pane_open(
        crate::network_host::network(),
        &volume_id,
        cmdr_drives::let_go_if_unmounted,
    );
    // Only expand tilde for local volumes (not MTP)
    let expanded_path = if volume_id == *root_volume_id_ref() {
        expand_tilde(&path)
    } else {
        path.clone()
    };
    // The pane's path, read at the edge (`wire_path`): a trailing `/` goes, a
    // POSIX `/x` reads as the volume-relative path it is on a phone or a share, and
    // a `..` (no pane stands on one) is refused as the sender bug it is.
    let path = crate::commands::wire_path::on_volume(&expanded_path)
        .map_err(|refused| format!("{}: {}", refused.path, refused.why))?;
    // An original a failed swap left aside in this folder goes back to its name
    // now, not at the drive's next arrival: the user opened the folder it's
    // missing from. One lock when nothing waits; the settle runs in the background.
    crate::operations_host::announce_folder_listed(&volume_id, &path);
    listings().start(ListingRequest {
        id: ListingId::from_wire(listing_id.as_str()),
        volume_id,
        path,
        include_hidden,
        sort_by,
        sort_order,
        dir_sort_mode: directory_sort_mode.unwrap_or_default(),
        wants: wants.unwrap_or_default(),
    });
    Ok(StreamingListingStartResult {
        listing_id,
        status: ListingStatus::Loading,
    })
}

#[tauri::command]
#[specta::specta]
pub async fn cancel_listing(listing_id: String) {
    listings().cancel(&ListingId::from_wire(listing_id));
}

#[allow(clippy::too_many_arguments, reason = "Tauri commands require top-level arguments")]
#[tauri::command]
#[specta::specta]
pub async fn resort_listing(
    listing_id: String,
    sort_by: SortColumn,
    sort_order: SortOrder,
    directory_sort_mode: Option<DirectorySortMode>,
    cursor_filename: Option<String>,
    include_hidden: bool,
    selection: Option<PaneSelection>,
    expected_sequence: Option<u64>,
) -> Result<ResortResult, ListingLookupError> {
    let selection = selection.map(PaneSelection::normalized);
    listings()
        .resort_settled(
            &ListingId::from_wire(listing_id),
            (sort_by, sort_order, directory_sort_mode.unwrap_or_default()),
            include_hidden,
            PaneMarks {
                cursor_filename: cursor_filename.as_deref(),
                selection: selection.as_ref(),
            },
            expected_sequence,
        )
        .await
}

/// Says what the pane showing `listing_id` wants read for its rows (Finder tags today).
/// The backend sweeps a listing's tags only while a pane wants them.
#[tauri::command]
#[specta::specta]
pub async fn set_listing_wants(listing_id: String, wants: ListingWants) -> Result<(), ListingLookupError> {
    listings().set_wants(&ListingId::from_wire(listing_id), wants)
}

#[tauri::command]
#[specta::specta]
pub async fn get_file_range(
    listing_id: String,
    start: usize,
    count: usize,
    include_hidden: bool,
) -> Result<Vec<FileEntry>, ListingLookupError> {
    listings().file_range(
        &ListingId::from_wire(listing_id),
        RowSpan { start, count },
        include_hidden,
    )
}

/// Returns the widest filename's text-only width (in px) per Brief-mode column.
///
/// Pure read path: takes a snapshot of the listing cache for `listing_id` and
/// measures each column's widest filename from the font store (`cmdr-brief-columns`).
/// The FE applies chrome + clamp on top.
///
/// Answers without waiting on measurement. A filename containing a code point
/// the font cache hasn't measured is costed at the average width and that code
/// point comes back in `missingCodePoints`; the FE measures those, calls
/// `extend_font_metrics`, and re-queries for exact widths.
///
/// Failures arrive as a typed `BriefColumnsIpcError { kind, message }`. The FE
/// branches on `kind` alone (`fontMetricsNotReady` drives a measure-and-retry,
/// `listingNotFound` / `timeout` / `other` a bounded backoff retry,
/// `invalidItemsPerColumn` an immediate give-up); `message` is log text only.
#[tauri::command]
#[specta::specta]
pub async fn get_brief_column_text_widths(
    listing_id: String,
    items_per_column: usize,
    has_parent: bool,
    font_id: String,
    include_hidden: bool,
) -> Result<BriefColumnWidths, BriefColumnsIpcError> {
    blocking_typed_result_with_timeout(
        Duration::from_secs(2),
        BriefColumnsIpcError::timeout,
        |detail| BriefColumnsIpcError::from(BriefColumnsError::Other(detail)),
        move || {
            compute_brief_column_text_widths(&BriefColumnsQuery {
                listing_id,
                items_per_column,
                has_parent,
                font_id,
                include_hidden,
            })
            .map_err(BriefColumnsIpcError::from)
        },
    )
    .await
}

/// Compare directories (⇧F2): which rows each pane should mark against the
/// other. A pure read of the two cached listings; see `listing/compare.rs`.
#[tauri::command]
#[specta::specta]
pub async fn compare_directories(
    left_listing_id: String,
    left_include_hidden: bool,
    right_listing_id: String,
    right_include_hidden: bool,
    mode: CompareDirectoriesMode,
) -> Result<CompareDirectoriesResult, CompareDirectoriesError> {
    // Off the IPC thread: two large listings mean two O(n) passes with a fold per name.
    blocking_typed_result_with_timeout(
        Duration::from_secs(10),
        || CompareDirectoriesError::TimedOut,
        |detail| CompareDirectoriesError::Internal { detail },
        move || {
            listings()
                .compare_directories(
                    (&ListingId::from_wire(left_listing_id), left_include_hidden),
                    (&ListingId::from_wire(right_listing_id), right_include_hidden),
                    mode,
                )
                .map_err(CompareDirectoriesError::from)
        },
    )
    .await
}

/// Calculates the sizes of folders the pane shows (⌥⇧⏎; `paths` for Space on a
/// folder), sending each reading as `listing-index-sizes-changed`. A request
/// while a count of the same listing runs joins its queue. Resolves when the
/// count ends: done, or stopped by [`cancel_folder_size_count`]. See
/// `listing_index_sizes/count/`.
#[tauri::command]
#[specta::specta]
pub async fn count_folder_sizes(
    app: tauri::AppHandle,
    listing_id: String,
    include_hidden: bool,
    paths: Option<Vec<String>>,
) -> Result<FolderSizeCountOutcome, CountFolderSizesError> {
    use tauri_specta::Event;
    let sink = move |event: crate::listing_index_sizes::ListingIndexSizesChanged| {
        let _ = event.emit(&app);
    };
    // Boxed to keep the dispatched future small (`commands/DETAILS.md` § "What a dispatch costs the main thread").
    Box::pin(crate::listing_index_sizes::count::count(
        &ListingId::from_wire(listing_id),
        include_hidden,
        paths.as_deref(),
        &sink,
    ))
    .await
}

/// Stops the folder-size count running for `listing_id` (Esc). Reports whether one was running.
#[tauri::command]
#[specta::specta]
pub async fn cancel_folder_size_count(listing_id: String) -> bool {
    crate::listing_index_sizes::count::cancel(&ListingId::from_wire(listing_id))
}

#[tauri::command]
#[specta::specta]
pub async fn find_file_index(
    listing_id: String,
    name: String,
    include_hidden: bool,
) -> Result<Option<usize>, ListingLookupError> {
    listings().find_file_index(&ListingId::from_wire(listing_id), &name, include_hidden)
}

/// The row whose entry's path is exactly `path`, where the cursor lands when a pane comes
/// back to a list whose row names aren't the key it left by: the Servers list (`smb://`),
/// whose rows read as a server's friendly name while the share list the pane left is
/// `smb://<key>`. A plain walk of the visible rows: such a list is a handful of rows, and
/// `with_rows` is the engine's one read over them.
///
/// ❗ When no row has that path, the row that stands for the server the share list lists
/// (`share_list_volume::servers_row_path`, by identity): a share list opened at a Bonjour
/// twin's path belongs to the row of the server saved by its IP, which lists under the IP's
/// path, so a lookup by path alone left the cursor on the first row.
#[tauri::command]
#[specta::specta]
pub async fn find_path_index(
    listing_id: String,
    path: String,
    include_hidden: bool,
) -> Result<Option<usize>, ListingLookupError> {
    let id = ListingId::from_wire(listing_id);
    let position = |path: &str| {
        listings().with_rows(&id, include_hidden, |rows| {
            rows.iter().position(|entry| entry.path == path)
        })
    };
    match position(&path)? {
        Some(found) => Ok(Some(found)),
        None => {
            match cmdr_network::share_list_volume::servers_row_path(crate::network_host::network().live.registry, &path)
            {
                Some(row_path) if row_path != path => position(&row_path),
                _ => Ok(None),
            }
        }
    }
}

#[tauri::command]
#[specta::specta]
pub async fn find_file_indices(
    listing_id: String,
    names: Vec<String>,
    include_hidden: bool,
) -> Result<std::collections::HashMap<String, usize>, ListingLookupError> {
    listings().find_file_indices(&ListingId::from_wire(listing_id), &names, include_hidden)
}

/// Returns the backend index of the highest-scoring fuzzy match for `query` in
/// the cached listing, or `None` when nothing matches. Powers the type-to-jump
/// feature in `FilePane.svelte`. Hidden entries are skipped when `include_hidden`
/// is false. The frontend adjusts for the synthetic `..` parent offset before
/// setting the cursor (the parent entry is never in the listing cache).
#[tauri::command]
#[specta::specta]
pub async fn find_first_fuzzy_match(
    listing_id: String,
    query: String,
    include_hidden: bool,
) -> Result<Option<usize>, FuzzyJumpError> {
    listings().fuzzy_find_first_match(&ListingId::from_wire(listing_id), &query, include_hidden)
}

#[tauri::command]
#[specta::specta]
pub async fn get_file_at(
    listing_id: String,
    index: usize,
    include_hidden: bool,
) -> Result<Option<FileEntry>, ListingLookupError> {
    listings().file_at(&ListingId::from_wire(listing_id), index, include_hidden)
}

/// The entry immediately before or after the one named `name`, in one call.
///
/// For a caller holding a row it knows rather than an index it trusts: a chained
/// rename asks for the row beside the file its editor is open on, because a
/// re-sort moves every index it could have kept while the name stays the name.
#[tauri::command]
#[specta::specta]
pub async fn get_file_beside(
    listing_id: String,
    name: String,
    side: RowBeside,
    include_hidden: bool,
) -> Result<Option<FileEntry>, ListingLookupError> {
    listings().file_beside(&ListingId::from_wire(listing_id), &name, side, include_hidden)
}

/// The first part of the multi-volume RAR set the row named `name` is a later
/// part of (`movie.part2.rar` → `movie.part1.rar`, `backup.r00` → `backup.rar`),
/// when this listing shows it, else `None`: what Enter on a dimmed later part
/// opens instead of handing it to the default app. The naming rule and the
/// lookup are the backend's (`cmdr_listing::VisibleRows::archive_set_first_part`); the
/// frontend asks only for a name its `isArchiveContinuationName` mirror flags.
#[tauri::command]
#[specta::specta]
pub async fn get_archive_set_first_part(
    listing_id: String,
    name: String,
    include_hidden: bool,
) -> Result<Option<FileEntry>, ListingLookupError> {
    listings().with_rows(&ListingId::from_wire(listing_id), include_hidden, |rows| {
        rows.archive_set_first_part(&name).cloned()
    })
}

#[tauri::command]
#[specta::specta]
pub async fn list_directory_end(listing_id: String) {
    listings().end(&ListingId::from_wire(listing_id));
}

/// The panes' heartbeat: keeps the named listings safe from the orphan reaper and
/// returns the ids no longer cached, which the frontend re-lists.
/// See `Listings::keep_alive`.
#[tauri::command]
#[specta::specta]
pub async fn keep_listings_alive(listing_ids: Vec<String>) -> Vec<String> {
    let ids: Vec<ListingId> = listing_ids.into_iter().map(ListingId::from_wire).collect();
    listings()
        .keep_alive(&ids)
        .into_iter()
        .map(|id| id.as_str().to_string())
        .collect()
}

/// Tells the backend the pane showing `listing_id` now shows (or hides) hidden
/// files. Its `directory-diff` events speak that pane's rows, and skip changes
/// to rows it doesn't show, so the pane calls this before re-reading its rows
/// after the hidden-files toggle. `selection` is in backend rows and the shape the
/// frontend found shorter, and comes back in the shorter shape too (#1972).
#[tauri::command]
#[specta::specta]
pub async fn set_listing_include_hidden(
    listing_id: String,
    include_hidden: bool,
    expected_sequence: Option<u64>,
    cursor_filename: Option<String>,
    selection: Option<PaneSelection>,
) -> Result<ResortResult, ListingLookupError> {
    let selection = selection.map(PaneSelection::normalized);
    listings().set_include_hidden(
        &ListingId::from_wire(listing_id),
        include_hidden,
        expected_sequence,
        PaneMarks {
            cursor_filename: cursor_filename.as_deref(),
            selection: selection.as_ref(),
        },
    )
}

/// Consume a selection only while it still names the committed backend rows.
#[tauri::command]
#[specta::specta]
pub async fn get_selection_snapshot(
    listing_id: String,
    include_hidden: bool,
    selected_indices: Vec<usize>,
    expected_sequence: u64,
) -> Result<SelectionSnapshot, ListingLookupError> {
    listings().selection_snapshot(
        &ListingId::from_wire(listing_id),
        include_hidden,
        &selected_indices,
        expected_sequence,
    )
}

/// The full entries on the selected rows, only while they still name the
/// committed backend rows.
#[tauri::command]
#[specta::specta]
pub async fn get_selection_entries(
    listing_id: String,
    include_hidden: bool,
    selected_indices: Vec<usize>,
    expected_sequence: u64,
) -> Result<Vec<FileEntry>, ListingLookupError> {
    listings().selection_entries(
        &ListingId::from_wire(listing_id),
        include_hidden,
        &selected_indices,
        expected_sequence,
    )
}

/// The delete dialog's input, only while the rows still name the committed
/// backend rows: every selected path and the counts, but only the first
/// `preview_limit` entries whole (#1965).
#[tauri::command]
#[specta::specta]
pub async fn get_delete_selection(
    listing_id: String,
    include_hidden: bool,
    selected_indices: Vec<usize>,
    expected_sequence: u64,
    preview_limit: usize,
) -> Result<DeleteSelection, ListingLookupError> {
    listings().delete_selection(
        &ListingId::from_wire(listing_id),
        include_hidden,
        &selected_indices,
        expected_sequence,
        preview_limit,
    )
}

/// Sets the quick filter of the pane showing `listing_id` (an empty one clears
/// it), and returns the new row count plus where the cursor's file and the
/// selected files landed in the filtered rows. With `refuse_empty`, a filter
/// that matches nothing is refused (`accepted: false`).
#[tauri::command]
#[specta::specta]
#[allow(clippy::too_many_arguments, reason = "Tauri commands require top-level arguments")]
pub async fn set_listing_name_filter(
    listing_id: String,
    filter: PaneFilter,
    include_hidden: bool,
    cursor_filename: Option<String>,
    selected_indices: Vec<usize>,
    refuse_empty: bool,
    expected_sequence: Option<u64>,
) -> Result<NameFilterResult, ListingLookupError> {
    let selection = PaneSelection::rows(selected_indices);
    listings().set_name_filter_guarded(
        &ListingId::from_wire(listing_id),
        &filter,
        include_hidden,
        PaneMarks {
            cursor_filename: cursor_filename.as_deref(),
            selection: Some(&selection),
        },
        if refuse_empty {
            OnNoMatch::Refuse
        } else {
            OnNoMatch::Apply
        },
        expected_sequence,
    )
}

/// The Finder tags on the listing's rows and how many rows carry each, whatever the quick filter
/// hides. Waits until every row's tags are read (`listing-progress` with `readingTags` meanwhile),
/// so push the pane's wants first; ends as `superseded` once no pane wants the tags.
#[tauri::command]
#[specta::specta]
pub async fn get_listing_tags(listing_id: String, include_hidden: bool) -> Result<Vec<ListingTag>, ListingLookupError> {
    listings().tags(&ListingId::from_wire(listing_id), include_hidden).await
}

/// The listing's path when a non-local volume's own watcher claims to see every
/// writer of it, so an unforced [`refresh_listing`] can skip the re-read. `None`
/// whenever the re-read has to happen: local volume, unregistered volume, no
/// cache entry, or a watcher that admits it misses writes.
async fn watcher_backed_listing_path(listing_id: &ListingId) -> Option<AppPathBuf> {
    let (volume_id, path) = listings().location(listing_id)?;
    let resolved = get_volume_manager().resolve(&volume_id, &path).await;
    let volume = resolved.volume?;
    let watcher_sees_every_writer =
        volume.local_path().is_none() && volume.listing_watch_coverage(&resolved.path) == WatchCoverage::EveryWriter;
    watcher_sees_every_writer.then_some(path)
}

/// Re-reads a directory listing, emitting any diff.
///
/// `force` says whose idea the refresh was. `true` is an explicit "re-read this
/// now" from the user (⌘R) or an agent (the MCP `refresh` tool), and always
/// re-reads. `false` is a background top-up after a write op (mkdir, rename,
/// move), where a re-read is only worth paying for when nothing else keeps the
/// cache fresh.
///
/// So `force: false` short-circuits when the listing lives on a **non-local**
/// volume that reports [`WatchCoverage::EveryWriter`]. There the cache is being
/// kept fresh by the volume's `notify_mutation` pipeline (per-file `Added` /
/// `Removed` / `Modified` events patched into the listing cache after every
/// successful mutation), so a full `list_directory` re-read is pure redundancy
/// and costs a lot on slow backends: a 1k-entry MTP folder takes ~17 s and holds
/// the USB session, colliding with the user's next op. A listing inside a local
/// zip qualifies too (its content watch claims `EveryWriter`); there the edit
/// driver re-reads it before the op completes (`archive_edit::engine::show_the_edit`).
///
/// `force: true` skips that check, because `EveryWriter` is a claim about the
/// volume's OWN writes, not about everyone's: SMB's watcher misses writes made
/// from another machine, so answering a user's refresh out of the cache would be
/// a lie. The cost is bounded by how rarely a person presses ⌘R, which is the
/// whole reason the write-op callers stay unforced.
///
/// Local volumes always re-read either way. FSEvents on macOS races with
/// `/tmp` ↔ `/private/tmp` symlink resolution and with the fixture-recreate
/// beforeEach loops we run in E2E, so the cache is not reliably fresh at the
/// moment `refresh_listing` lands — and a local `list_directory` is
/// sub-millisecond, so paying for a re-read is the right trade.
///
/// Returns `TimedOut { data: (), timed_out: false }` immediately when the
/// short-circuit fires, matching the `timed_out: false` shape the FE already
/// handles on the fast-path.
///
/// Note: only this command is gated. The FSEvents/SMB/MTP watcher callbacks call
/// `handle_directory_change` directly and are intentionally left alone — they're
/// how the cache stays in sync in the first place.
#[tauri::command]
#[specta::specta]
pub async fn refresh_listing(listing_id: String, force: bool) -> TimedOut<()> {
    refresh_listing_within(ListingId::from_wire(listing_id), force, REFRESH_WAIT).await
}

/// How long [`refresh_listing`] waits for the re-read before answering
/// `timed_out: true`. The re-read runs on regardless; this is only how long the
/// caller blocks.
const REFRESH_WAIT: Duration = Duration::from_secs(2);

/// [`refresh_listing`] with the wait spelled out, so tests don't spend it.
async fn refresh_listing_within(listing_id: ListingId, force: bool, wait: Duration) -> TimedOut<()> {
    // Forcing skips the volume lookup as well as the short-circuit: the answer
    // can't change the outcome, and resolving reaches out to the volume manager.
    if !force && let Some(path) = watcher_backed_listing_path(&listing_id).await {
        log::debug!(
            target: "refresh_listing",
            "refresh_listing: short-circuit, watcher-backed non-local listing (listing_id={}, path={})",
            listing_id,
            cmdr_fs::log_private::LogPrivate::dir_path(&path),
        );
        return TimedOut {
            data: (),
            timed_out: false,
        };
    }

    // Spawned, not awaited in place: the wait must never DROP the re-read. A
    // dropped `list_directory` abandons an MTP read mid-PTP-transaction (which
    // wedges the phone until it's replugged) and throws away the very re-read the
    // caller asked for. Dropping a `JoinHandle` only detaches the task, so a slow
    // read runs to completion and emits its diff whenever it lands. The wait
    // decides how long the CALLER blocks, nothing else.
    let reread = tokio::spawn(async move {
        crate::drives_host::watches().handle_directory_change(&listing_id).await;
    });
    let timed_out = tokio::time::timeout(wait, reread).await.is_err();
    TimedOut { data: (), timed_out }
}

/// Returns total file/dir counts and sizes, plus selection stats if `selection` is given.
///
/// `selection` is in backend rows and in the shape the frontend found shorter
/// (`cmdr_listing::PaneSelection`), so ⌘A over 200k rows, with or without some rows taken
/// out since, ships a range and its exceptions rather than 200k indices (#1969).
///
/// On the blocking pool: the tally walks every row, so it grows with the folder, and a
/// 200k-row count held on an async worker starves every other future scheduled there.
#[tauri::command]
#[specta::specta]
pub async fn get_listing_stats(
    listing_id: String,
    include_hidden: bool,
    selection: Option<PaneSelection>,
) -> Result<ListingStats, ListingLookupError> {
    let id = ListingId::from_wire(listing_id.as_str());
    let stats = tokio::task::spawn_blocking(move || listings().stats(&id, include_hidden, selection.as_ref()));
    // A `JoinError` means the count panicked (the panic hook has reported it) or the
    // runtime is shutting down: either way no answer is coming, and `Gone` makes the pane
    // re-list rather than wait.
    stats.await.unwrap_or(Err(ListingLookupError::Gone { listing_id }))
}

/// Re-enriches cached listing entries with fresh drive index data.
///
/// On the blocking pool rather than inline: this one runs two indexed SQLite
/// queries, and a whole-volume index update (a scan finishing) runs it for every
/// open listing. An async worker held for the length of a database query starves every
/// other future scheduled on it, which is the same shape of problem as the main
/// thread, one layer down.
#[tauri::command]
#[specta::specta]
pub async fn refresh_listing_index_sizes(listing_id: String) -> Result<(), String> {
    match tokio::task::spawn_blocking(move || listings().refresh_index_sizes(&ListingId::from_wire(listing_id))).await {
        Ok(()) => Ok(()),
        // A `JoinError` means the blocking task panicked, so no answer is coming.
        Err(join_error) => Err(join_error.to_string()),
    }
}

// ============================================================================
// Benchmarking support
// ============================================================================

/// Logs a frontend benchmark event to stderr (unified timeline with Rust events).
/// Only logs if RUSTY_COMMANDER_BENCHMARK=1 is set.
#[tauri::command]
#[specta::specta]
#[allow(
    clippy::print_stderr,
    reason = "Benchmark output intentionally bypasses log framework"
)]
pub fn benchmark_log(message: String) {
    if cmdr_fs::benchmark::is_enabled() {
        eprintln!("{}", message);
    }
}

#[cfg(test)]
#[path = "refresh_listing_test.rs"]
mod refresh_listing_test;
