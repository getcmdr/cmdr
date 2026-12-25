/**
 * Shared utilities for BriefList and FullList components.
 */

import { asset } from '$app/paths'
import type { FileEntry, SyncStatus } from '../types'
import {
  enrichPackages,
  enrichTags,
  getFileRange,
  getDirStatsBatch,
  type DirStats,
  type FileIndexState,
  type FolderSizes,
  type FolderCoverage,
} from '#lib/tauri-commands/index.js'
import { prefetchIcons, prefetchCustomFolderIcons } from '#lib/icon-cache.js'
import { getUseAppIconsForDocuments } from '#lib/settings/reactive-settings.svelte.js'
import { getSetting } from '#lib/settings/settings-store.js'
import { formatInteger } from '#lib/intl/number-format.js'
import type { IconName } from '#lib/ui/icons/icon-map.js'
import type { MessageKey } from '#lib/intl/keys.gen.js'
import type { TranslationParams } from '#lib/intl/messages.svelte.js'
import { requestPendingCommitCounts } from '../git/commit-count-fill'
import { onlineOnlyLine, someIndexedLine } from '#lib/media-index/online-only.js'
import { rowStatusBadge, type RowStatusBadge } from '../network/server-row-words'

export type { RowStatusBadge } from '../network/server-row-words'

export type { DirStats } from '#lib/tauri-commands/index.js'

/** Gets the prefetch buffer size from settings (items to load around visible range) */
export function getPrefetchBufferSize(): number {
  return getSetting('advanced.prefetchBufferSize')
}

/** Sync status icon paths - returns undefined if no icon should be shown */
export function getSyncIconPath(status: SyncStatus | undefined): string | undefined {
  if (!status) return undefined
  const iconMap: Record<SyncStatus, string | undefined> = {
    synced: asset('icons/sync-synced.svg'),
    online_only: asset('icons/sync-online-only.svg'),
    always_kept: asset('icons/sync-always-kept.svg'),
    uploading: asset('icons/sync-uploading.svg'),
    downloading: asset('icons/sync-downloading.svg'),
    unknown: undefined,
  }
  return iconMap[status]
}

/**
 * The light-mode twin of `getSyncIconPath`, for the badges whose dark-mode colors lack contrast on a
 * light row or a white document icon. Only "only in the cloud" has one: one solid, slightly deeper light blue
 * (`#38bdf8`, fill and outline alike), shown through a `<picture>` source.
 */
export function getSyncIconLightPath(status: SyncStatus | undefined): string | undefined {
  return status === 'online_only' ? asset('icons/sync-online-only-light.svg') : undefined
}

/** The sync badge's spoken name, for exactly the statuses `getSyncIconPath` draws a badge for. */
export function getSyncStatusLabelKey(status: SyncStatus | undefined): MessageKey | undefined {
  if (!status) return undefined
  const keyMap: Record<SyncStatus, MessageKey | undefined> = {
    synced: 'fileExplorer.fileIcon.sync.synced',
    online_only: 'fileExplorer.fileIcon.sync.onlineOnly',
    always_kept: 'fileExplorer.fileIcon.sync.alwaysKept',
    uploading: 'fileExplorer.fileIcon.sync.uploading',
    downloading: 'fileExplorer.fileIcon.sync.downloading',
    unknown: undefined,
  }
  return keyMap[status]
}

/**
 * The status dot a row's icon wears, chosen OUTSIDE `FileIcon` like the sync badge: a Servers
 * row's server status, or a saved share's on its share list, worded by
 * `network/server-row-words.ts`. `null` for every other row. ❌ No status branch inside the
 * icon or the views: they draw what this answers.
 */
export function rowBadgeFor(entry: FileEntry): RowStatusBadge | null {
  return rowStatusBadge(entry)
}

/** The resolved top-right image-index badge for a file OR folder row: a glyph plus
 *  its tooltip. `null` means render no badge. The tooltip is EITHER a static i18n
 *  `tooltipKey` (file badges, one per state) OR an already-resolved `tooltip` string
 *  (folder badges, which interpolate the `accounted/eligible` counts and so can't be a
 *  static key). Exactly one of the two is set; `FileIcon` renders whichever it finds. */
export interface ImageIndexBadge {
  icon: IconName
  tooltipKey?: MessageKey
  tooltip?: string
}

/**
 * Maps a file's backend-classified image-index `state` to its top-right badge (glyph
 * + tooltip i18n key), or `null` for no badge. `notApplicable` (a non-media file) and
 * an absent state both render nothing. Pure and exhaustive over `FileIndexState`, so
 * the compiler flags a missing case if the backend adds a state; unit-tested.
 */
export function getImageIndexBadge(state: FileIndexState | undefined): ImageIndexBadge | null {
  if (!state) return null
  switch (state) {
    case 'indexed':
      return { icon: 'circle-check', tooltipKey: 'fileExplorer.imageIndex.file.indexed' }
    case 'pending':
      return { icon: 'circle-dashed', tooltipKey: 'fileExplorer.imageIndex.file.pending' }
    // Not in the queue, and the row's own cloud badge says where the photo is: the same quiet glyph.
    case 'onlineOnly':
      return { icon: 'circle-dashed', tooltipKey: 'fileExplorer.imageIndex.file.onlineOnly' }
    case 'indexing':
      return { icon: 'hourglass', tooltipKey: 'fileExplorer.imageIndex.file.indexing' }
    case 'stale':
      return { icon: 'rotate-cw', tooltipKey: 'fileExplorer.imageIndex.file.stale' }
    case 'failed':
      return { icon: 'circle-x', tooltipKey: 'fileExplorer.imageIndex.file.failed' }
    case 'excluded':
      return { icon: 'circle-slash', tooltipKey: 'fileExplorer.imageIndex.file.excluded' }
    case 'notApplicable':
      return null
  }
}

/**
 * Maps a folder's subtree image-index coverage to its top-right badge (glyph + a
 * resolved `accounted/eligible` tooltip), or `null` for no badge. Two visible states:
 * all-indexed (`accounted >= eligible`) → `circle-check`; some-pending
 * (`accounted < eligible`) → `circle-dot` (a distinct hollow-with-center glyph, quieter
 * than the file `pending` dashes). `eligible === 0` (nothing here is on the to-be-indexed
 * list) and an absent coverage both render nothing. Photos left out because they're only in the
 * cloud are named in the tooltip, and a folder with any never reads as all-indexed.
 *
 * The tooltip carries the subtree fraction, so it can't be a static i18n key: `t` is
 * passed in (kept pure/testable), and counts ride as preformatted `*Text` params with the
 * raw integers alongside for plural selection (the `#lib/intl` count convention).
 */
export function getFolderCoverageBadge(
  coverage: FolderCoverage | undefined,
  t: (key: MessageKey, params?: TranslationParams) => string,
): ImageIndexBadge | null {
  if (!coverage || coverage.eligible === 0) return null
  const { accounted, eligible } = coverage
  const onlineOnly = onlineOnlyLine(coverage.onlineOnly, t)
  if (onlineOnly !== null) {
    return { icon: 'circle-dot', tooltip: someIndexedLine(Math.min(accounted, eligible), eligible, onlineOnly, t) }
  }
  if (accounted >= eligible) {
    return {
      icon: 'circle-check',
      tooltip: t('fileExplorer.imageIndex.folder.allIndexed', {
        total: eligible,
        totalText: formatInteger(eligible),
      }),
    }
  }
  return {
    icon: 'circle-dot',
    tooltip: t('fileExplorer.imageIndex.folder.someIndexed', {
      done: accounted,
      doneText: formatInteger(accounted),
      total: eligible,
      totalText: formatInteger(eligible),
    }),
  }
}

/**
 * Creates a parent directory entry (".."). When `stats` is provided, the entry
 * carries the CURRENT directory's recursive size fields, so the ".." row shows
 * the total for the folder we're looking at, not the folder we'd navigate into.
 */
export function createParentEntry(parentPath: string, stats?: DirStats): FileEntry {
  return {
    name: '..',
    path: parentPath,
    isDirectory: true,
    isSymlink: false,
    permissions: 0o755,
    owner: '',
    group: '',
    iconId: 'dir',
    recursiveSize: stats?.recursiveSize,
    recursivePhysicalSize: stats?.recursivePhysicalSize,
    shownSize: stats?.shownSize,
    recursiveFileCount: stats?.recursiveFileCount,
    recursiveDirCount: stats?.recursiveDirCount,
    // The ".." row shows the CURRENT folder's size — the exact dir the user
    // watches drain — so carry its pending flag on first paint, not just after
    // the first in-place refresh tick.
    recursiveSizePending: stats?.recursiveSizePending,
    // Carry the honest-size coverage flags so a partially-scanned current dir
    // shows `..` as a `≥` lower bound (or `—`), not a confident exact number.
    recursiveSizeComplete: stats?.recursiveSizeComplete,
    recursiveSizeStale: stats?.recursiveSizeStale,
  }
}

/** Gets entry at global index, handling ".." entry */
export function getEntryAt(
  globalIndex: number,
  hasParent: boolean,
  parentPath: string,
  cachedEntries: FileEntry[],
  cachedRange: { start: number; end: number },
  parentStats?: DirStats,
): FileEntry | undefined {
  if (hasParent && globalIndex === 0) {
    return createParentEntry(parentPath, parentStats)
  }

  // Backend index (without ".." entry)
  const backendIndex = hasParent ? globalIndex - 1 : globalIndex

  // Find in cached entries
  if (backendIndex >= cachedRange.start && backendIndex < cachedRange.end) {
    return cachedEntries[backendIndex - cachedRange.start]
  }

  return undefined
}

/**
 * The UI index a path occupies in the loaded window, or `undefined` when the
 * window isn't holding that row.
 *
 * The inverse of `getEntryAt`, and the way to address the window by something
 * that survives a re-sort. The window is refetched on a throttle while the
 * cursor is reconciled against every diff the moment it lands, so an index that
 * means one row to the cursor can mean another to the window; a path means the
 * same row to both.
 *
 * Two rows can share a path (`createRowKeys`); then `cursorIndex` picks its own row, so a
 * chained rename steps on from the row it's on.
 */
export function indexOfEntry(
  path: string,
  hasParent: boolean,
  cachedEntries: FileEntry[],
  cachedRange: { start: number; end: number },
  cursorIndex: number,
): number | undefined {
  const atCursor = cursorIndex - (hasParent ? 1 : 0) - cachedRange.start
  if (atCursor >= 0 && cachedEntries[atCursor]?.path === path) return cursorIndex
  const found = cachedEntries.findIndex((entry) => entry.path === path)
  if (found === -1) return undefined
  return cachedRange.start + found + (hasParent ? 1 : 0)
}

/** Parameters for fetchVisibleRange */
export interface FetchRangeParams {
  listingId: string
  startItem: number
  endItem: number
  hasParent: boolean
  totalCount: number
  includeHidden: boolean
  cachedRange: { start: number; end: number }
  onSyncStatusRequest?: (paths: string[]) => void
  onIndexStatusRequest?: (paths: string[]) => void
  /** Request folder-coverage badges for the visible DIRECTORY rows (folders only). */
  onFolderCoverageRequest?: (folderPaths: string[]) => void
  /**
   * The pane wants its rows' Finder tags (`paneWantsTags`): visible rows then get theirs first,
   * ahead of the backend's sweep. False reads no tag at all.
   */
  wantsTags: boolean
  /**
   * Bypass the "already cached" short-circuit. Set when the backing listing
   * changed (e.g. a `directory-diff` event added/removed entries within the
   * cached range) so the cached entries are stale even though the range
   * indices haven't moved.
   */
  force?: boolean
}

/** Result of fetchVisibleRange */
export interface FetchRangeResult {
  entries: FileEntry[]
  range: { start: number; end: number }
}

/** Calculates the fetch range for visible items with prefetch buffer */
export function calculateFetchRange(params: {
  startItem: number
  endItem: number
  hasParent: boolean
  totalCount: number
}): { fetchStart: number; fetchEnd: number } {
  const { startItem, endItem, hasParent, totalCount } = params

  // Account for ".." entry
  let adjustedStart = startItem
  let adjustedEnd = endItem
  if (hasParent) {
    adjustedStart = Math.max(0, adjustedStart - 1)
    adjustedEnd = Math.max(0, adjustedEnd - 1)
  }

  // Add prefetch buffer
  const prefetchBuffer = getPrefetchBufferSize()
  const fetchStart = Math.max(0, adjustedStart - prefetchBuffer / 2)
  const fetchEnd = Math.min(hasParent ? totalCount - 1 : totalCount, adjustedEnd + prefetchBuffer / 2)

  return { fetchStart, fetchEnd }
}

/** Checks if the needed range is already cached */
export function isRangeCached(
  fetchStart: number,
  fetchEnd: number,
  cachedRange: { start: number; end: number },
): boolean {
  return fetchStart >= cachedRange.start && fetchEnd <= cachedRange.end
}

/** Fetches entries for a visible range with prefetch buffer */
export async function fetchVisibleRange(params: FetchRangeParams): Promise<FetchRangeResult | null> {
  const {
    listingId,
    startItem,
    endItem,
    hasParent,
    totalCount,
    includeHidden,
    cachedRange,
    onSyncStatusRequest,
    onIndexStatusRequest,
    onFolderCoverageRequest,
    wantsTags,
    force,
  } = params

  const { fetchStart, fetchEnd } = calculateFetchRange({ startItem, endItem, hasParent, totalCount })

  // Only fetch if needed range isn't cached (unless `force` says the cache is stale)
  if (!force && isRangeCached(fetchStart, fetchEnd, cachedRange)) {
    return null // Already cached
  }

  const entries = await getFileRange(listingId, fetchStart, fetchEnd - fetchStart, includeHidden)

  // Prefetch icons for visible entries
  const iconIds = entries.map((e) => e.iconId).filter((id) => id)
  const useAppIcons = getUseAppIconsForDocuments()
  void prefetchIcons(iconIds, useAppIcons)

  const visibleDirPaths = prefetchCustomFolderIconsFor(entries, useAppIcons)
  // Ask macOS about the visible dotted folders the package list doesn't know; a
  // package comes back as a `directory-diff` carrying `isPackage` and a `pkg:`
  // icon. The backend filters the names and no-ops off the local disk.
  if (visibleDirPaths.length > 0) void enrichPackages(listingId, visibleDirPaths).catch(() => {})

  // Commit rows past the newest 5,000 arrive uncounted; count the ones on screen.
  requestPendingCommitCounts(listingId, entries)

  // Request sync status + image-index status for visible paths
  const paths = entries.map((e) => e.path)
  onSyncStatusRequest?.(paths)
  onIndexStatusRequest?.(paths)
  // Folder-coverage badges only apply to the visible DIRECTORY rows (reuse the same
  // filtered list the folder-icon prefetch above uses).
  onFolderCoverageRequest?.(visibleDirPaths)

  // Enrich Finder tags for the visible range, mirroring the custom-folder-icon
  // getxattr prefetch above. The backend defers the tag getxattr off the bulk
  // listing hot path, no-ops on non-local backends and already-correct ranges,
  // and emits a coalesced `directory-diff` only for rows that changed. Gated by
  // `paneWantsTags` (the Tags column, name dots, or a tags sort, on an OS that has
  // color tags), so no tag is read for a pane that shows none.
  if (wantsTags) {
    // Fire-and-forget; swallow rejections so a transient IPC failure (or a test
    // without the Tauri bridge) can't surface as an unhandled rejection.
    void enrichTags(listingId, paths).catch(() => {})
  }

  return {
    entries,
    range: { start: fetchStart, end: fetchStart + entries.length },
  }
}

/**
 * Checks if cache props changed in a way that warrants a hard refresh (invalidate
 * cold-context metadata and force a visible-range fetch).
 *
 * Hard refreshes are for cold context changes: navigation, hidden-files toggle,
 * sort, explicit refresh. `totalCount` changes alone (caused by `directory-diff`
 * events during bulk ops) trigger a *soft* refresh instead — the visible range
 * refetches in the background and atomically replaces, so the user never sees
 * an empty pane mid-burst.
 */
export function shouldResetCache(
  current: { listingId: string; includeHidden: boolean; cacheGeneration: number },
  previous: { listingId: string; includeHidden: boolean; cacheGeneration: number },
): boolean {
  return (
    current.listingId !== previous.listingId ||
    current.includeHidden !== previous.includeHidden ||
    current.cacheGeneration !== previous.cacheGeneration
  )
}

/**
 * Detects and fetches custom-folder icons for the real folders among `entries`, returning
 * their paths. The backend defers that detection (`getxattr`, `desktop.ini`) off the
 * bulk-listing hot path, so it runs only for the bounded set of rows on screen. Plain
 * folders stay generic; listed packages already arrive as `pkg:` ids.
 */
function prefetchCustomFolderIconsFor(entries: FileEntry[], useAppIcons: boolean): string[] {
  const dirPaths = entries.filter((e) => e.isDirectory && !e.isSymlink).map((e) => e.path)
  void prefetchCustomFolderIcons(dirPaths, useAppIcons)
  return dirPaths
}

/**
 * Re-fetches icons for already-cached entries, after a flush (theme, accent, app color,
 * "use app icons"). Custom-icon folders are asked about again too: they keep the `dir`
 * iconId, so their flushed `path:` icons would otherwise stay gone until the next
 * navigation (#1479).
 */
export function refetchIconsForEntries(entries: FileEntry[]): void {
  if (entries.length === 0) return
  const iconIds = entries.map((e) => e.iconId).filter((id) => id)
  const useAppIcons = getUseAppIconsForDocuments()
  void prefetchIcons(iconIds, useAppIcons)
  prefetchCustomFolderIconsFor(entries, useAppIcons)
}

/**
 * Updates index size fields (recursiveSize, recursiveFileCount, recursiveDirCount)
 * in-place on cached entries. Only directory entries are queried.
 * Mutates entries directly so Svelte 5 fine-grained reactivity updates only affected DOM nodes.
 *
 * When `currentPath` is provided, it's included in the same batch IPC call and
 * its stats are returned so the caller can show the current folder's total on
 * the ".." row. Returns `null` if the current folder isn't indexed yet.
 */
export async function updateIndexSizesInPlace(
  cachedEntries: FileEntry[],
  currentPath?: string,
): Promise<DirStats | null> {
  // Collect directory paths and their indices in the array
  const dirIndices: number[] = []
  const dirPaths: string[] = []
  for (let i = 0; i < cachedEntries.length; i++) {
    if (cachedEntries[i].isDirectory) {
      dirIndices.push(i)
      dirPaths.push(cachedEntries[i].path)
    }
  }

  // Append currentPath as the last query so we can pick its stats off the end.
  const hasCurrent = currentPath !== undefined && currentPath !== ''
  if (hasCurrent) dirPaths.push(currentPath)

  if (dirPaths.length === 0) return null

  let stats: (DirStats | null)[]
  try {
    stats = await getDirStatsBatch(dirPaths)
  } catch {
    // Silently ignore -- indexing may not be initialized
    return null
  }

  for (let j = 0; j < dirIndices.length; j++) {
    writeFolderReading(cachedEntries[dirIndices[j]], stats[j])
  }

  return hasCurrent ? (stats[stats.length - 1] ?? null) : null
}

/**
 * Writes one index reading onto a cached folder entry. Mutates in place so Svelte 5's fine-grained
 * reactivity touches only the DOM whose text actually changes.
 */
function writeFolderReading(entry: FileEntry, stat: DirStats | null | undefined): void {
  if (stat) {
    entry.recursiveSize = stat.recursiveSize
    entry.recursivePhysicalSize = stat.recursivePhysicalSize
    entry.shownSize = stat.shownSize
    entry.recursiveFileCount = stat.recursiveFileCount
    entry.recursiveDirCount = stat.recursiveDirCount
    entry.recursiveHasSymlinks = stat.recursiveHasSymlinks
    entry.recursiveSizeComplete = stat.recursiveSizeComplete
    entry.recursiveSizeStale = stat.recursiveSizeStale
  }
  // The hourglass flag updates on every reading, even a missing one, so a dir that has drained
  // clears back to false instead of staying stuck-on from a prior tick.
  entry.recursiveSizePending = stat?.recursiveSizePending ?? false
}

/**
 * Applies the readings `listing-index-sizes-changed` carries to the cached rows they name, with no
 * IPC: the backend already read them (and wrote them into its listing cache). Rows outside the
 * cached window are skipped; they arrive fresh when fetched. Returns whether any cached row changed.
 */
export function applyFolderSizes(cachedEntries: FileEntry[], folders: FolderSizes[]): boolean {
  if (folders.length === 0) return false
  const byPath = new Map(folders.map((folder) => [folder.path, folder.stats]))
  let touched = false
  for (const entry of cachedEntries) {
    if (!byPath.has(entry.path)) continue
    writeFolderReading(entry, byPath.get(entry.path))
    touched = true
  }
  return touched
}

/**
 * Hands out a `{#each}` key per row of one window: the path, plus a count for a path that repeats.
 * A mounted share can list two files under one path (`crates/cmdr-operations/DETAILS.md` § "Two files
 * under one listed name"), and a repeated key throws in release builds too, taking the pane down.
 */
export function createRowKeys(): (path: string) => string {
  const seen = new Map<string, number>()
  return (path) => {
    const earlier = seen.get(path) ?? 0
    seen.set(path, earlier + 1)
    // No path holds a NUL, so a counted key can't equal another row's path.
    return earlier === 0 ? path : `${path}\0${String(earlier)}`
  }
}
