// On-demand virtual scrolling API (listing-based), sync status, font metrics

import {
  commands,
  events,
  type CompareDirectoriesMode,
  type CompareDirectoriesResult,
  type Initiator,
  type NameFilterResult,
  type PaneFilter,
  type PaneSelection,
  type RowBeside,
} from '#lib/ipc/bindings.js'
import type {
  FileEntry,
  ListingStats,
  ResortResult,
  SortColumn,
  SortOrder,
  StreamingListingStartResult,
  SyncStatus,
} from '../file-explorer/types'
// Streaming-listing event payload types come from the generated typed-events
// bindings (the Rust `TauriListingEventSink` struct shapes drive these).
import type {
  ListingCancelledEvent,
  ListingCompleteEvent,
  ListingErrorEvent,
  ListingOpeningEvent,
  ListingProgressEvent,
  ListingReadCompleteEvent,
  ListingRespelledEvent,
  ListingWants,
  ListingStalledEvent,
  ParentRowSwitch,
  TopFolderParent,
} from '#lib/ipc/bindings.js'
import type { TimedOut } from './ipc-types'
import { forwardIpc, listenEvent, throwIpcError, unwrapIpc, unwrapVoidIpc } from './ipc-types'
import { throwListingLookupError } from './listing-gone'
import { awaitMutation, type MutationWaitOptions } from './mutation-reply'
import type { ListingDirectorySortMode } from '#lib/settings/index.js'

export type {
  ListingOpeningEvent,
  ListingStalledEvent,
  ListingProgressEvent,
  ListingReadCompleteEvent,
  ListingCompleteEvent,
  ListingErrorEvent,
  ListingCancelledEvent,
  ListingRespelledEvent,
  ParentRowSwitch,
  TopFolderParent,
}

/**
 * Starts a new streaming directory listing.
 * Returns immediately with listing ID and "loading" status.
 * Progress is reported via events: listing-progress, listing-complete, listing-error, listing-cancelled.
 * @param volumeId - Volume ID (like "root", "mtp-336592896:65537").
 * @param path - Directory path to list. Supports tilde expansion (~) for local volumes.
 * @param includeHidden - Whether to include hidden files in total count.
 * @param sortBy - Column to sort by.
 * @param sortOrder - Ascending or descending.
 * @param listingId - Unique identifier for the listing (used for cancellation)
 * @param directorySortMode - Where directories go: first (like files, or always by name), or mixed with files.
 * @param wants - What the pane wants read for the rows (tags), so a fresh listing starts its sweep at once.
 */
export async function listDirectoryStart(
  volumeId: string,
  path: string,
  includeHidden: boolean,
  sortBy: SortColumn,
  sortOrder: SortOrder,
  listingId: string,
  directorySortMode?: ListingDirectorySortMode,
  wants?: ListingWants,
): Promise<StreamingListingStartResult> {
  const res = await commands.listDirectoryStartStreaming(
    volumeId,
    path,
    includeHidden,
    sortBy,
    sortOrder,
    directorySortMode ?? null,
    listingId,
    wants ?? null,
  )
  if (res.status === 'error') throwIpcError(res.error)
  return res.data
}

/**
 * Says what the pane showing `listingId` wants read for its rows (Finder tags today). The
 * backend sweeps a listing's tags only while a pane wants them, so push it whenever
 * `paneWantsTags`' inputs change. A listing that isn't cached yet answers `gone`; the wants
 * `listDirectoryStart` carried cover that window.
 */
export const setListingWants = unwrapIpc(() => commands.setListingWants, throwListingLookupError)

/**
 * The Finder tags on the listing's rows, each with how many rows carry it, whatever the quick
 * filter hides. Resolves once every row's tags are read (`listing-progress` says how far that is),
 * so push the wants first. Rejects with a typed `superseded` once no pane wants the tags.
 */
export const getListingTags = unwrapIpc(() => commands.getListingTags, throwListingLookupError)

/**
 * Cancels an in-progress streaming directory listing.
 * The task will emit a listing-cancelled event when it stops.
 * @param listingId - The listing ID to cancel.
 */
export const cancelListing = forwardIpc(() => commands.cancelListing)

/**
 * Re-sorts an existing cached listing in-place.
 * More efficient than creating a new listing when you just want to change the sort order.
 * @param listingId - The listing ID from listDirectoryStart.
 * @param sortBy - Column to sort by.
 * @param sortOrder - Ascending or descending.
 * @param cursorFilename - Optional filename to track; returns its new index after sorting.
 * @param includeHidden - Whether to include hidden files when calculating cursor index.
 * @param selection - The selection to track through the re-sort, in BACKEND rows and the shape
 *   `IndexSelection.toMirror()` chose; the result's `newSelection` comes back in the shorter shape.
 * @param directorySortMode - Where directories go: first (like files, or always by name), or mixed with files.
 * @public
 */
export async function resortListing(
  listingId: string,
  sortBy: SortColumn,
  sortOrder: SortOrder,
  cursorFilename: string | undefined,
  includeHidden: boolean,
  selection?: PaneSelection,
  directorySortMode?: ListingDirectorySortMode,
  expectedSequence: number | null = null,
): Promise<ResortResult> {
  const res = await commands.resortListing(
    listingId,
    sortBy,
    sortOrder,
    directorySortMode ?? null,
    cursorFilename ?? null,
    includeHidden,
    selection ?? null,
    expectedSequence,
  )
  if (res.status === 'error') throwListingLookupError(res.error)
  return res.data
}

/**
 * Gets a range of entries from a cached listing.
 * @param listingId - The listing ID from listDirectoryStart.
 * @param start - Start index (0-based).
 * @param count - Number of entries to return.
 * @param includeHidden - Whether to include hidden files.
 */
export async function getFileRange(
  listingId: string,
  start: number,
  count: number,
  includeHidden: boolean,
): Promise<FileEntry[]> {
  const res = await commands.getFileRange(listingId, start, count, includeHidden)
  if (res.status === 'error') throwListingLookupError(res.error)
  return res.data as FileEntry[]
}

export type { CompareDirectoriesMode, CompareDirectoriesResult }

/**
 * Compare directories (⇧F2): the rows each pane should mark against the other,
 * in each pane's own row space (no `..` offset).
 */
export async function compareDirectories(
  leftListingId: string,
  leftIncludeHidden: boolean,
  rightListingId: string,
  rightIncludeHidden: boolean,
  mode: CompareDirectoriesMode,
): Promise<CompareDirectoriesResult> {
  const res = await commands.compareDirectories(
    leftListingId,
    leftIncludeHidden,
    rightListingId,
    rightIncludeHidden,
    mode,
  )
  if (res.status === 'error') {
    if (res.error.type === 'gone') throwListingLookupError(res.error)
    throwIpcError(res.error)
  }
  return res.data
}

/**
 * Calculates folder sizes in a pane (⌥⇧⏎; `paths` for Space on a folder). Each
 * reading arrives as `listing-index-sizes-changed`; this resolves when the count
 * ends. Throws with `type` `gone` or `notConnected` when it can't start.
 */
export const countFolderSizes = unwrapIpc(() => commands.countFolderSizes)

/** Stops the folder-size count running in a pane. Reports whether one was running. */
export const cancelFolderSizeCount = forwardIpc(() => commands.cancelFolderSizeCount)

/**
 * Finds the index of a file by name in a cached listing.
 * @param listingId - The listing ID from listDirectoryStart.
 * @param name - Filename to find.
 * @param includeHidden - Whether to include hidden files when calculating index.
 */
export const findFileIndex = unwrapIpc(() => commands.findFileIndex, throwListingLookupError)

/**
 * Finds the row whose entry's path is exactly `path` in a cached listing: where the cursor
 * lands on a list whose row names aren't the key a pane left by (the Servers list).
 */
export const findPathIndex = unwrapIpc(() => commands.findPathIndex, throwListingLookupError)

/**
 * Finds the indices of multiple files by name in a cached listing (batch version of `findFileIndex`).
 * Returns only found names as keys; removed files are absent from the map.
 */
export const findFileIndices = unwrapIpc(() => commands.findFileIndices, throwListingLookupError)

/**
 * Returns the backend index of the highest-scoring fuzzy match for `query`,
 * or `null` if nothing matches or the listing is empty. Powers the type-to-jump
 * feature. The result is a BACKEND index; the caller must add 1 when the
 * listing has a synthetic ".." parent.
 * @param listingId - The listing ID from listDirectoryStart.
 * @param query - The buffer the user has typed. Lowercased before scoring.
 * @param includeHidden - Whether dotfiles count as candidates.
 */
export const findFirstFuzzyMatch = unwrapIpc(() => commands.findFirstFuzzyMatch)

/**
 * Gets a single file at the given index.
 * @param listingId - The listing ID from listDirectoryStart.
 * @param index - Index of the file to get.
 * @param includeHidden - Whether to include hidden files when calculating index.
 */
export async function getFileAt(listingId: string, index: number, includeHidden: boolean): Promise<FileEntry | null> {
  const res = await commands.getFileAt(listingId, index, includeHidden)
  if (res.status === 'error') throwListingLookupError(res.error)
  return res.data as FileEntry | null
}

/**
 * Gets the entry sitting immediately before or after the one named `name`, or
 * `null` when that name isn't in the listing or there's no row on that side.
 *
 * For a caller that knows a row rather than an index: the backend resolves the
 * anchor and reads its neighbour under one lock, so a rename landing mid-call
 * can't move the row out from under a resolved index. A chained rename asks this
 * for the row beside the file its editor is open on.
 * @param listingId - The listing ID from listDirectoryStart.
 * @param name - Name of the row to read from.
 * @param side - Which side of it to read.
 * @param includeHidden - Whether hidden files count as rows.
 */
export async function getFileBeside(
  listingId: string,
  name: string,
  side: RowBeside,
  includeHidden: boolean,
): Promise<FileEntry | null> {
  const res = await commands.getFileBeside(listingId, name, side, includeHidden)
  if (res.status === 'error') throwListingLookupError(res.error)
  return res.data as FileEntry | null
}

/**
 * The first part of the multi-volume RAR set the row named `name` is a later part
 * of (`movie.part2.rar` → `movie.part1.rar`, `backup.r00` → `backup.rar`), when the
 * listing shows it, else `null`. The backend owns the naming rule and the lookup.
 * @param listingId - The listing ID from listDirectoryStart.
 * @param name - Name of the later part's row.
 * @param includeHidden - Whether hidden files count as rows.
 */
export async function getArchiveSetFirstPart(
  listingId: string,
  name: string,
  includeHidden: boolean,
): Promise<FileEntry | null> {
  const res = await commands.getArchiveSetFirstPart(listingId, name, includeHidden)
  if (res.status === 'error') throwListingLookupError(res.error)
  return res.data as FileEntry | null
}

/**
 * What Enter does with the `.exe` at `path` on `volumeId`, after one bounded look (at most 1 MiB, once;
 * the backend remembers the answer, and gives up after 2 s): `archive` browses it as a self-extracting
 * RAR, `program` launches it as ever, `cancelled` means `cancelSfxProbe(probeId)` stopped it. The row's
 * `isArchive` stays false for every `.exe`.
 */
export const probeSfxArchive = forwardIpc(() => commands.probeSfxArchive)

/**
 * How writes into the archive at `path` on `volumeId` go, by the format the backend confirmed
 * from its bytes: `writable` for a zip, `readOnly` for any other archive, `notAnArchive` when
 * nothing routes there. What a pane asks for an archive whose extension the person added, which
 * names no format (`confirmed-writable-archives.svelte.ts`).
 */
export const archiveWritability = forwardIpc(() => commands.archiveWritability)

/** Stops the probe `probeId` names (Esc): it answers `cancelled`. A no-op once it answered. */
export const cancelSfxProbe = forwardIpc(() => commands.cancelSfxProbe)

/**
 * Ends a directory listing and cleans up the cache.
 * @param listingId - The listing ID to clean up.
 */
export const listDirectoryEnd = forwardIpc(() => commands.listDirectoryEnd)

/**
 * The panes' heartbeat: keeps the named listings safe from the backend's orphan
 * reaper and returns the ids it no longer holds. Driven by `file-explorer/pane/listing/listing-liveness.ts`.
 * @param listingIds - Every listing a pane currently shows.
 */
export const keepListingsAlive = forwardIpc(() => commands.keepListingsAlive)

/**
 * Tells the backend whether the pane showing this listing shows hidden files. Its
 * `directory-diff` events number the pane's rows and skip rows it doesn't show.
 * @param listingId - The listing ID from listDirectoryStart.
 * @param includeHidden - The pane's hidden-files setting.
 */
export const setListingIncludeHidden = unwrapIpc(() => commands.setListingIncludeHidden, throwListingLookupError)

/**
 * Paths and counts resolved under one lock, only for the caller's exact row state:
 * the pane's applied `expectedSequence` and its own hidden-files setting. A typed
 * `changed` refusal means the rows moved since the pane applied them, so the old
 * row numbers would name other files. Every read of a selection goes through here
 * or `getSelectionEntries` (or `getDeleteSelection`).
 */
export const getSelectionSnapshot = unwrapIpc(() => commands.getSelectionSnapshot, throwListingLookupError)

/**
 * The full entries on the selected backend rows, under the same revision guard as
 * `getSelectionSnapshot`: a cursor row's or attachment's whole entry. F8 reads `getDeleteSelection`.
 */
export async function getSelectionEntries(
  listingId: string,
  includeHidden: boolean,
  selectedIndices: number[],
  expectedSequence: number,
): Promise<FileEntry[]> {
  const res = await commands.getSelectionEntries(listingId, includeHidden, selectedIndices, expectedSequence)
  if (res.status === 'error') throwListingLookupError(res.error)
  return res.data as FileEntry[]
}

/** The delete dialog's input: every selected path in selection order, the counts, and only the first `previewLimit` entries whole. */
export interface DeleteSelection {
  paths: string[]
  preview: FileEntry[]
  fileCount: number
  folderCount: number
  symlinkCount: number
  itemSizes: number[] | null
}

/**
 * The delete dialog's input, under the same revision guard as `getSelectionSnapshot`. Costs one path per
 * selected row and `previewLimit` whole entries, so F8 on 200,000 rows doesn't ship 200,000 entries (#1965).
 */
export async function getDeleteSelection(
  listingId: string,
  includeHidden: boolean,
  selectedIndices: number[],
  expectedSequence: number,
  previewLimit: number,
): Promise<DeleteSelection> {
  const res = await commands.getDeleteSelection(
    listingId,
    includeHidden,
    selectedIndices,
    expectedSequence,
    previewLimit,
  )
  if (res.status === 'error') throwListingLookupError(res.error)
  return res.data as DeleteSelection
}

/**
 * Sets the quick filter of the pane showing this listing (an empty one clears
 * it), carrying the cursor's file and the selection into the filtered rows.
 * @param listingId - The listing ID from listDirectoryStart.
 * @param filter - The name (`*` and `?` are wildcards) and the tags, as `tag-filter-grammar.ts` parsed them.
 * @param includeHidden - The pane's hidden-files setting.
 * @param cursorFilename - The file under the cursor, to find in the new rows.
 * @param selectedIndices - Backend indices of the selected files.
 * @param refuseEmpty - Refuse a filter that matches nothing (`accepted: false`), keeping the old filter.
 */
export async function setListingNameFilter(
  listingId: string,
  filter: PaneFilter,
  includeHidden: boolean,
  cursorFilename: string | undefined,
  selectedIndices: number[],
  refuseEmpty: boolean,
  expectedSequence: number | null = null,
): Promise<NameFilterResult> {
  const res = await commands.setListingNameFilter(
    listingId,
    filter,
    includeHidden,
    cursorFilename ?? null,
    selectedIndices,
    refuseEmpty,
    expectedSequence,
  )
  if (res.status === 'error') throwListingLookupError(res.error)
  return res.data
}

/**
 * Re-reads a listing, emitting any diff.
 *
 * `force` is required rather than defaulted, because the two callers mean
 * different things and the difference is expensive. Pass `true` only for an
 * explicit "re-read this now" from the user (⌘R) or an agent (the MCP `refresh`
 * tool): it bypasses the backend short-circuit that answers out of the cache on
 * a volume whose watcher claims to see every writer, which is a lie on SMB.
 * Pass `false` for a top-up after a write op, where the short-circuit is what
 * keeps a 1k-entry MTP folder from costing ~17 s. Rationale lives with
 * `refresh_listing` in `commands/file_system/listing.rs`.
 */
export const refreshListing = forwardIpc(() => commands.refreshListing)

/** Re-enriches cached listing entries with fresh drive index data (recursive_size). */
export const refreshListingIndexSizes = unwrapVoidIpc(() => commands.refreshListingIndexSizes)

/**
 * Gets statistics about a cached listing.
 * Returns total file/dir counts and sizes. If `selection` is given, also returns
 * statistics for the selected rows.
 * @param listingId - The listing ID from listDirectoryStart.
 * @param includeHidden - Whether to include hidden files in calculations.
 * @param selection - The selection in BACKEND rows (`toBackendSelection`), in the shape
 *   `IndexSelection.toMirror()` chose: ⌘A plus some deselections is a range and its exceptions.
 */
export async function getListingStats(
  listingId: string,
  includeHidden: boolean,
  selection?: PaneSelection,
): Promise<ListingStats> {
  const res = await commands.getListingStats(listingId, includeHidden, selection ?? null)
  if (res.status === 'error') throwListingLookupError(res.error)
  return res.data
}

/**
 * Begins a native drag with explicit file paths, for every drag: a single row
 * the frontend holds, a pane selection resolved through the revision-checked
 * `getSelectionSnapshot`, and the search-results snapshot's paths. The source
 * volume id decides the pasteboard layout for the whole session (file URLs for
 * a local one, file promises for a virtual one; `native_drag/type_plan.rs`);
 * `null` defaults to a local session.
 */
export const startDragPaths = unwrapVoidIpc(() => commands.startDragPaths)

/**
 * Marks a self-drag as active and stores the rich image path. The native swizzle will:
 * - Hide the OS drag image over our window (swap to transparent in `draggingEntered:`)
 * - Show the rich image outside the window (swap back in `draggingExited:`)
 * @param richImagePath - Path to the rich canvas-rendered drag image.
 */
export const prepareSelfDragOverlay = forwardIpc(() => commands.prepareSelfDragOverlay)

/**
 * Clears self-drag state after drop or cancellation.
 */
export const clearSelfDragOverlay = forwardIpc(() => commands.clearSelfDragOverlay)

/**
 * Pushes the frontend's resolved drop operation (`none` where nothing can be dropped) down to
 * the native side so the OS-drawn feedback tracks reality. macOS: a self-drag's "+" copy badge
 * (Copy → +, Move → no badge; wry's `draggingEntered:` would answer `Copy` unconditionally).
 * Windows: Cmdr's drop target's cursor, for every drag. No-op on Linux.
 */
export const setSelfDragResolvedOperation = forwardIpc(() => commands.setSelfDragResolvedOp)

/** The host's own name and path limits, each in its unit, for a path typed before any destination answers. */
export const getPathLimits = forwardIpc(() => commands.getPathLimits)

/**
 * Which names the filesystem holding `dir` on `volumeId` takes, for a name field's keystroke
 * check. Asked once per editor; the backend answers `posix` when it can't tell in time, and the
 * create or rename itself checks again.
 */
export const getNameRules = forwardIpc(() => commands.getNameRules)

/**
 * The name of one item of a finished scan preview whose extra data (Windows' alternate data
 * streams) the destination's drive can't store, or `null` when nothing would stay behind. Takes the
 * scan's id, the destination's volume, and its folder.
 */
export const findStreamLeftBehind = forwardIpc(() => commands.findStreamLeftBehind)

/**
 * Checks if a path exists.
 * @param path - Path to check.
 * @param volumeId - Optional volume ID. Defaults to "root" for local filesystem.
 * @returns True if the path exists.
 */
export async function pathExists(path: string, volumeId?: string): Promise<boolean> {
  const result = await commands.pathExists(volumeId ?? null, path)
  return result.data
}

/**
 * Like `pathExists`, but returns the full `TimedOut<boolean>` so the caller can tell
 * "doesn't exist" from "couldn't tell" (timeout, or SMB volume in `Disconnected` state).
 * Use this where treating a transient connection blip as "deleted" would be wrong;
 * for example, the directory-eviction poll in `FilePane.svelte`.
 */
export async function pathExistsChecked(path: string, volumeId?: string): Promise<TimedOut<boolean>> {
  return commands.pathExists(volumeId ?? null, path)
}

/**
 * `pathExistsChecked` for a write's destination (the transfer and compress dialogs):
 * a name the volume holds in another Unicode spelling (`café` composed vs
 * decomposed on an SMB share) counts as there, since the write lands on that
 * entry. A navigation keeps `pathExistsChecked`, which means these exact bytes.
 */
export async function destinationExists(path: string, volumeId?: string): Promise<TimedOut<boolean>> {
  return commands.destinationExists(volumeId ?? null, path)
}

/**
 * The archive at `path`, or a numbered name beside it (`w (1).zip`) when that one is taken, as
 * the Compress dialog suggests it. `null` when the volume couldn't say.
 */
export async function freeArchivePath(path: string, volumeId: string): Promise<string | null> {
  return commands.freeArchivePath(volumeId, path)
}

/**
 * Batched top-level "is this a directory?" probe for a list of absolute paths.
 * Returns a per-path array index-aligned with `paths`: `true` = directory,
 * `false` = file, `null` = unknown (the path doesn't resolve to the local
 * filesystem — a virtual MTP/SMB path, a vanished entry, or a permission error).
 *
 * Used by the drag-and-drop transfer path to split dropped paths into files vs.
 * folders. Never walks subtrees; one IPC regardless of count. On a batch
 * timeout (a hung mount) every entry comes back `null`, so the caller cleanly
 * degrades to its approximate-count fallback rather than blocking the drop.
 */
export async function statPathsKinds(paths: string[]): Promise<(boolean | null)[]> {
  const result = await commands.statPathsKinds(paths)
  return result.data
}

/**
 * Whether the link at `path` on `volumeId` points at a folder, FOLLOWING it (`statPathsKinds` reports a
 * link as a link). The look Enter takes at a link its listing left unfollowed; bounded on the backend,
 * and `false` for a volume with no local files.
 */
export async function linkTargetIsDir(volumeId: string, path: string): Promise<boolean> {
  return commands.linkTargetIsDir(volumeId, path)
}

/**
 * `paths` in the spelling `volumeId` stores them under, index-aligned. For paths
 * that entered from OUTSIDE Cmdr (a Finder drag-in, a paste of files copied in
 * Finder): the macOS kernel mount spells accented names decomposed, which a
 * direct SMB connection stores another way and would miss. Call it once, where
 * the paths enter; a path with no other stored spelling comes back as given.
 */
export async function storedSpellings(volumeId: string, paths: string[]): Promise<string[]> {
  const result = await commands.storedSpellings(volumeId, paths)
  return result.data
}

/**
 * The address the transfer box's text means. The box shows its prefill address with every
 * escape as U+FFFD, so the text a person leaves there isn't an address: the backend maps it
 * back against `prefill` and the sources' own names (`edited_destination`, over
 * `AppNameBuf::from_edit`), keeping what they left untouched.
 */
export async function editedDestination(prefill: string, edited: string, sourcePaths: string[]): Promise<string> {
  return commands.editedDestination(prefill, edited, sourcePaths)
}

/**
 * Creates a new directory. Resolves once it landed, however slow the volume is;
 * `wait.onStillRunning` says when it's being slow (`./mutation-reply.ts`).
 * @param parentPath - The parent directory path.
 * @param name - The folder name to create.
 * @param volumeId - Optional volume ID. Defaults to "root" for local filesystem.
 */
export async function createDirectory(
  parentPath: string,
  name: string,
  volumeId: string | undefined,
  initiator: Initiator,
  wait?: MutationWaitOptions,
): Promise<void> {
  await awaitMutation(() => commands.createDirectory(volumeId ?? null, parentPath, name, initiator), wait)
}

/**
 * Creates a new empty file. Same waiting as `createDirectory`.
 * @param parentPath - The parent directory path.
 * @param name - The filename to create.
 * @param volumeId - Optional volume ID. Defaults to "root" for local filesystem.
 */
export async function createFile(
  parentPath: string,
  name: string,
  volumeId: string | undefined,
  initiator: Initiator,
  wait?: MutationWaitOptions,
): Promise<void> {
  await awaitMutation(() => commands.createFile(volumeId ?? null, parentPath, name, initiator), wait)
}

// ============================================================================
// Sync status and font metrics (support file list display)
// ============================================================================

/**
 * Gets sync status for multiple file paths.
 * Returns a map of path -> sync status, with timeout flag.
 * Only works on macOS with files in cloud-synced folders (Dropbox, iCloud, etc.)
 * @param paths - Array of absolute file paths.
 * @returns Map of path -> SyncStatus, with timeout flag
 */
export async function getSyncStatus(paths: string[]): Promise<TimedOut<Record<string, SyncStatus>>> {
  try {
    return await commands.getSyncStatus(paths)
  } catch {
    // Command not available (non-macOS) - return empty map
    return { data: {}, timedOut: false }
  }
}

/**
 * Stores the eagerly measured widths for a font, replacing any existing entry.
 *
 * Code points and widths travel as parallel arrays, not a
 * `Record<codePoint, width>`: the object form spends a quoted key per entry,
 * and there are thousands of them.
 *
 * @param fontId - Font identifier (like "system-400-12")
 * @param codePoints - Code points, parallel to `widths`
 * @param widths - Width in pixels for each code point
 */
export async function storeFontMetrics(fontId: string, codePoints: number[], widths: number[]): Promise<void> {
  const { invoke } = await import('@tauri-apps/api/core')
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic (<R: tauri::Runtime>); excluded from typed bindings
  await invoke('store_font_metrics', { fontId, codePoints, widths })
}

/**
 * Merges on-demand measured widths into a font's existing entry.
 *
 * Serves the fill-in loop: `getBriefColumnTextWidths` reports the code points
 * it had no width for, the frontend measures exactly those, and this folds them
 * in so every later query is exact.
 */
export async function extendFontMetrics(fontId: string, codePoints: number[], widths: number[]): Promise<void> {
  const { invoke } = await import('@tauri-apps/api/core')
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic (<R: tauri::Runtime>); excluded from typed bindings
  await invoke('extend_font_metrics', { fontId, codePoints, widths })
}

/**
 * Checks if font metrics are available for a font ID.
 * @param fontId - Font identifier to check
 * @returns True if metrics are cached
 */
export const hasFontMetrics = forwardIpc(() => commands.hasFontMetrics)

/**
 * Drops every custom theme font's widths (memory and disk) whose family isn't in
 * `keepFamilies`; the house family (`system`) always stays. Resolves to how many
 * files went, and throws when the prune didn't land.
 */
export const pruneFontMetrics = unwrapIpc(() => commands.pruneFontMetrics)

// ============================================================================
// Streaming-listing event helpers
// ============================================================================

/** Emitted just before `read_dir` starts (the slow part for network folders). */
export const onListingOpening = listenEvent(() => events.listingOpening)

/**
 * Emitted when a read goes several seconds without a new entry: the folder's volume
 * stopped answering. The listing keeps waiting and retrying; any later event for the
 * same id supersedes it.
 */
export const onListingStalled = listenEvent(() => events.listingStalled)

/** Emitted every ~200 ms with the running loaded-entry count. */
export const onListingProgress = listenEvent(() => events.listingProgress)

/** Emitted when `read_dir` finishes, before sorting and caching. */
export const onListingReadComplete = listenEvent(() => events.listingReadComplete)

/** Emitted when the listing is sorted, cached, and ready to render. */
export const onListingComplete = listenEvent(() => events.listingComplete)

/**
 * Emitted when an open listing now shows its directory under the volume's own
 * spelling of the same path (after the kernel mount hands a share to a direct
 * SMB connection). The pane adopts `path` and refetches its rows.
 */
export const onListingRespelled = listenEvent(() => events.listingRespelled)

/** Emitted when the listing fails (carries an optional typed `ListingError`). */
export const onListingError = listenEvent(() => events.listingError)

/** Emitted when the listing is cancelled (ESC, navigation away). */
export const onListingCancelled = listenEvent(() => events.listingCancelled)

/**
 * Measures per-column text widths for Brief view, given the current font metrics.
 * Passthrough: on failure the caller branches on `error.kind`
 * (`BriefColumnsErrorKind`), never on `error.message`, which is log text.
 */
export const getBriefColumnTextWidths = forwardIpc(() => commands.getBriefColumnTextWidths)
