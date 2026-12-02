// On-demand virtual scrolling API (listing-based), sync status, font metrics

import {
  commands,
  events,
  type CompareDirectoriesMode,
  type CompareDirectoriesResult,
  type Initiator,
  type NameFilterResult,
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
 */
export async function listDirectoryStart(
  volumeId: string,
  path: string,
  includeHidden: boolean,
  sortBy: SortColumn,
  sortOrder: SortOrder,
  listingId: string,
  directorySortMode?: ListingDirectorySortMode,
): Promise<StreamingListingStartResult> {
  const res = await commands.listDirectoryStartStreaming(
    volumeId,
    path,
    includeHidden,
    sortBy,
    sortOrder,
    directorySortMode ?? null,
    listingId,
  )
  if (res.status === 'error') throwIpcError(res.error)
  return res.data
}

export const cancelListing = forwardIpc(() => commands.cancelListing)

/**
 * Re-sorts an existing cached listing in-place.
 * More efficient than creating a new listing when you just want to change the sort order.
 * @param listingId - The listing ID from listDirectoryStart.
 * @param sortBy - Column to sort by.
 * @param sortOrder - Ascending or descending.
 * @param cursorFilename - Optional filename to track; returns its new index after sorting.
 * @param includeHidden - Whether to include hidden files when calculating cursor index.
 * @param selectedIndices - Optional indices of selected files to track through re-sort.
 * @param allSelected - If true, all files are selected (optimization).
 * @param directorySortMode - Where directories go: first (like files, or always by name), or mixed with files.
 * @public
 */
export async function resortListing(
  listingId: string,
  sortBy: SortColumn,
  sortOrder: SortOrder,
  cursorFilename: string | undefined,
  includeHidden: boolean,
  selectedIndices?: number[],
  allSelected?: boolean,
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
    selectedIndices ?? null,
    allSelected ?? null,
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

export const countFolderSizes = unwrapIpc(() => commands.countFolderSizes)

export const cancelFolderSizeCount = forwardIpc(() => commands.cancelFolderSizeCount)

export const findFileIndex = unwrapIpc(() => commands.findFileIndex, throwListingLookupError)

export const findPathIndex = unwrapIpc(() => commands.findPathIndex, throwListingLookupError)

export const findFileIndices = unwrapIpc(() => commands.findFileIndices, throwListingLookupError)

/** Backend index (caller adds 1 when the listing has a synthetic `".."` parent). */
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

export const listDirectoryEnd = forwardIpc(() => commands.listDirectoryEnd)

/** Driven by `file-explorer/pane/listing-liveness.ts`. */
export const keepListingsAlive = forwardIpc(() => commands.keepListingsAlive)

export const setListingIncludeHidden = unwrapIpc(() => commands.setListingIncludeHidden, throwListingLookupError)

/** Every read of a selection goes through here or `getSelectionEntries`. */
export const getSelectionSnapshot = unwrapIpc(() => commands.getSelectionSnapshot, throwListingLookupError)

/**
 * The full entries on the selected backend rows, under the same revision guard as
 * `getSelectionSnapshot`: the delete dialog's input, which shows names, sizes, and kinds.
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

/**
 * Sets the quick filter of the pane showing this listing (`null` or `''` clears
 * it), carrying the cursor's file and the selection into the filtered rows.
 * @param listingId - The listing ID from listDirectoryStart.
 * @param pattern - What the user typed; `*` and `?` are wildcards.
 * @param includeHidden - The pane's hidden-files setting.
 * @param cursorFilename - The file under the cursor, to find in the new rows.
 * @param selectedIndices - Backend indices of the selected files.
 * @param refuseEmpty - Refuse a pattern that matches nothing (`accepted: false`), keeping the old filter.
 */
export async function setListingNameFilter(
  listingId: string,
  pattern: string | null,
  includeHidden: boolean,
  cursorFilename: string | undefined,
  selectedIndices: number[],
  refuseEmpty: boolean,
  expectedSequence: number | null = null,
): Promise<NameFilterResult> {
  const res = await commands.setListingNameFilter(
    listingId,
    pattern,
    includeHidden,
    cursorFilename ?? null,
    selectedIndices,
    refuseEmpty,
    expectedSequence,
  )
  if (res.status === 'error') throwListingLookupError(res.error)
  return res.data
}

/** `force` is required: `true` for user/agent refresh (bypasses SMB cache), `false` for post-write top-up. */
export const refreshListing = forwardIpc(() => commands.refreshListing)

export const refreshListingIndexSizes = unwrapVoidIpc(() => commands.refreshListingIndexSizes)

export async function getListingStats(
  listingId: string,
  includeHidden: boolean,
  selectedIndices?: number[],
): Promise<ListingStats> {
  const res = await commands.getListingStats(listingId, includeHidden, selectedIndices ?? null)
  if (res.status === 'error') throwListingLookupError(res.error)
  return res.data
}

export const startDragPaths = unwrapVoidIpc(() => commands.startDragPaths)

export const prepareSelfDragOverlay = forwardIpc(() => commands.prepareSelfDragOverlay)

export const clearSelfDragOverlay = forwardIpc(() => commands.clearSelfDragOverlay)

/** No-op on Linux. */
export const setSelfDragResolvedOperation = forwardIpc(() => commands.setSelfDragResolvedOp)

export const getPathLimits = forwardIpc(() => commands.getPathLimits)

export const getNameRules = forwardIpc(() => commands.getNameRules)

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

export const hasFontMetrics = forwardIpc(() => commands.hasFontMetrics)

// ============================================================================
// Streaming-listing event helpers
// ============================================================================

export const onListingOpening = listenEvent(() => events.listingOpening)

export const onListingStalled = listenEvent(() => events.listingStalled)

export const onListingProgress = listenEvent(() => events.listingProgress)

export const onListingReadComplete = listenEvent(() => events.listingReadComplete)

export const onListingComplete = listenEvent(() => events.listingComplete)

export const onListingRespelled = listenEvent(() => events.listingRespelled)

export const onListingError = listenEvent(() => events.listingError)

export const onListingCancelled = listenEvent(() => events.listingCancelled)

/** Passthrough: caller branches on `error.kind` (`BriefColumnsErrorKind`). */
export const getBriefColumnTextWidths = forwardIpc(() => commands.getBriefColumnTextWidths)
