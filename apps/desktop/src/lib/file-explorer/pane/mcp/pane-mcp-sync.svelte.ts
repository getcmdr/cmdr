import {
  getFileRange,
  updateLeftPaneState,
  updateRightPaneState,
  type PaneFileEntry,
  type PaneState,
} from '#lib/tauri-commands/index.js'
import type { CanonicalPath } from '#lib/path/canonical.js'
import { parentRowPath } from '../listing/has-parent'
import type { ViewMode } from '#lib/app-status-store.js'
import type { MountErrorInfo, PaneListing, PaneSelection, SearchResultEntry, SortColumn } from '#lib/ipc/bindings.js'
import type { SnapshotSort } from '#lib/search/snapshot-store.svelte.js'
import { getWalkedGround, isVolumeAggregating } from '#lib/indexing/index-state.svelte.js'
import { isPathAffectedByWalk } from '#lib/indexing/walked-ground.js'
import { isDirSizeUpdating } from '../../views/full-list-utils'
import { displayedDateColumn } from '../../displayed-date'
import { snapshotMcpRows } from './snapshot-mcp-rows'
import { mcpRowName } from './mcp-row-name'
import type { PaneRowState } from '../listing/pane-row-state'
import { applyToCurrentRows } from '../listing/settled-rows'
import { PRESS_RETRY_MS } from '../listing/pressed-rows'
import type { VisibleRangePayload } from '../../types'

/** Whether one mirrored row's folder size can still move. */
type InFluxAnswer = (entry: { path: string; recursiveSizePending?: boolean | null }) => boolean

/**
 * The pane's "can this number still move" answer, resolved ONCE per push and
 * then asked per row — the same composition `FullList` renders its hourglass
 * from (`aggregating || under a walk || this dir's own pending writes`), so a
 * row marked `[size-unsettled]` in `cmdr://state` is exactly a row wearing the
 * hourglass on screen.
 *
 * Read outside a reactive context on purpose: a push is triggered (navigation,
 * selection, an `index-dir-updated` tick), not subscribed, so this wants the
 * current value, not a subscription. The index storm that moves these numbers
 * fires `index-dir-updated` throughout, which is what re-pushes.
 */
function inFluxAnswerFor(volumeId: string): InFluxAnswer {
  const ground = getWalkedGround(volumeId)
  const aggregating = isVolumeAggregating(volumeId)
  return (entry) =>
    isDirSizeUpdating(aggregating || isPathAffectedByWalk(ground, entry.path), entry.recursiveSizePending ?? false)
}

/**
 * Where a pane's listing stands, from the facts the pane renders it by. An error screen wins: it
 * replaces the list whether or not a load is still flagged. A re-sort held for tags
 * (`sorting/sort-hold.svelte.ts`) reads `readingTags` once its cover is up, so the MCP `sort` tool
 * can tell a held sort from one that never arrived.
 */
export function paneListingOf(pane: {
  hasError: boolean
  loading: boolean
  stalled: boolean
  readingTags: boolean
}): PaneListing {
  if (pane.hasError) return 'error'
  if (!pane.loading) return pane.readingTags ? 'readingTags' : 'settled'
  return pane.stalled ? 'stalled' : 'loading'
}

export interface PaneMcpSyncDeps {
  paneId: 'left' | 'right'
  /** Which revision of the listing the pane's selection, cursor, and count belong to. */
  rowState: Pick<PaneRowState, 'capture' | 'matches' | 'getRevision'>
  /**
   * Whether this pane's kind mirrors to the MCP `PaneState` store
   * (`VolumeCapabilities.syncsToMcp`). FilePane supplies this from its derived
   * caps, so the gate reads the kind capability, never a raw `volumeId ===`.
   */
  getSyncsToMcp: () => boolean
  getListingId: () => string
  /** Rows the BACKEND listing holds (no `..`). Zero on a pane with no listing. */
  getTotalCount: () => number
  /**
   * Rows the pane DISPLAYS, `..` included — FilePane's `effectiveTotalCount`. It
   * differs from `getTotalCount()` twice over: a pane with a parent row counts one
   * more, and a search-results pane counts its snapshot's entries while the backend
   * count sits at zero. This is what reaches `totalFiles`.
   */
  getRowCount: () => number
  /**
   * The kind's trailing action row as its mirror line when the mirrored window (`visibleEnd`,
   * exclusive) reaches it, else `null` (`trailing-row-pane.ts`). It's listed last at its screen
   * index, and `totalFiles` (`getRowCount`) never counts it: it's no file.
   */
  getTrailingEntry?: (visibleEnd: number) => PaneFileEntry | null
  /**
   * The search-results snapshot's entries when this pane is showing one, else
   * `null`. A snapshot pane has no listing to fetch rows from, so its rows come
   * from here instead (`snapshot-mcp-rows.ts`).
   */
  getSnapshotEntries: () => readonly SearchResultEntry[] | null
  /**
   * The order a search-results pane's rows are in, or `null` for the search
   * engine's ranked order. Meaningless on any other pane, which reads its sort
   * off `getSortBy` / `getSortOrder` instead.
   */
  getSnapshotSort: () => SnapshotSort | null
  getHasParent: () => boolean
  /** Where the `..` row leads out of a server's top folder (`top-folder-parent-pane.svelte.ts`), or `null`. */
  getParentLeadsTo: () => string | null
  getVisibleRangeStart: () => number
  getVisibleRangeEnd: () => number
  getCanonicalPath: () => CanonicalPath | null
  getCurrentPath: () => string
  getVolumeId: () => string
  getVolumeName: () => string | undefined
  getCursorIndex: () => number
  getViewMode: () => ViewMode
  /** The selection in the mirror's shorter shape (`IndexSelection.toMirror`), ❌ never an index array: ⌘A over 200k rows re-shipped them on every cursor move. */
  getSelection: () => PaneSelection
  getSortBy: () => SortColumn
  getSortOrder: () => string
  /**
   * The column the rows really follow (`FilePaneAPI.getEffectiveSortBy`): the
   * requested one, or Modified for a date the location doesn't record. `null`
   * before any rows landed, and for a snapshot in the ranked order.
   */
  getEffectiveSortBy: () => SortColumn | null
  getShowHiddenFiles: () => boolean
  getTypeToJump: () => {
    buffer: string
    indicatorVisible: boolean
    indicatorStale: boolean
  }
  getLastJumpMatchedName: () => string | null
  /** The quick filter's pattern; empty while no filter narrows the pane. */
  getQuickFilterPattern: () => string
  /**
   * Where the listing stands as the pane shows it: an error screen, a stalled read,
   * a load in flight, or settled. What tells an agent an empty folder from a stuck one.
   */
  getListing: () => PaneListing
  /**
   * A share mount that didn't go through on a server's share list (`share-mount.svelte.ts`),
   * or `null`: what `cmdr://state` says in place of a silent share list.
   */
  getMountError?: () => MountErrorInfo | null
}

/**
 * Mirrors a `FilePane`'s state into the MCP `PaneState` store so `cmdr://state`
 * reflects navigation, selection, and type-to-jump for MCP-driven tests/agents.
 */
/**
 * How many rows of the visible range `cmdr://state` carries. A cap rather than
 * the whole listing: an agent reads what the user is looking at, and a pane
 * showing 74,000 files would otherwise serialize all of them on every sync.
 */
const MAX_MIRRORED_ROWS = 100

/** How long a background push looks for rows that hold still before it pushes what it has. */
const BACKGROUND_SETTLE_MS = 300
/**
 * The same for a push a tool waits on. With `ROW_SETTLE_BUDGET_MS` before it (`select`), it has to
 * end inside the tool's 5 s round trip.
 */
const FLUSH_SETTLE_MS = 1500

export function createPaneMcpSync(deps: PaneMcpSyncDeps) {
  // Sort column names in MCP's vocabulary, the `sort` tool's `by` values (`panes.rs`'s
  // `RowDate` reads the date ones back).
  const sortFieldMap: Record<SortColumn, string> = {
    name: 'name',
    extension: 'ext',
    size: 'size',
    modified: 'modified',
    created: 'created',
    added: 'added',
    tags: 'tags',
    attributes: 'attributes',
  }

  /**
   * The `sort:` line `cmdr://state` renders for this pane, as an explicit
   * `field` / `order` pair.
   *
   * A SEARCH-RESULTS pane answers from its snapshot, never from the tab: the tab
   * still carries the sort of the folder the user came from, and reporting that
   * would tell an agent the rows are in an order they are not in. Its ranked
   * state reports `relevance:desc`, which is what a result set ranked
   * best-match-first is sorted by, rather than the `name:asc` a silent default
   * would have shown.
   *
   * ❗ Always explicit, never empty: the resource renderer substitutes
   * `name:asc` for an empty field, and a pane that pushed nothing there would be
   * described by that substitution instead of by itself.
   */
  function mcpSort(): { field: string; order: 'asc' | 'desc'; fallback: string | null } {
    const requested =
      deps.getSnapshotEntries() === null
        ? { column: deps.getSortBy(), order: deps.getSortOrder() }
        : deps.getSnapshotSort()
    if (!requested) return { field: 'relevance', order: 'desc', fallback: null }
    // The effective column only when it differs: a fallback never replaces the
    // requested column, which is what `sort` and the tab keep.
    const effective = deps.getEffectiveSortBy()
    return {
      field: sortFieldMap[requested.column],
      order: requested.order === 'ascending' ? 'asc' : 'desc',
      fallback: effective !== null && effective !== requested.column ? sortFieldMap[effective] : null,
    }
  }

  /**
   * Returns true when MCP shouldn't carry a BACKEND-listing file list for this
   * pane: no listing yet. A search-results pane also has no listing id, and its rows come from the
   * snapshot branch in `buildMcpFileList` before this is consulted. Extracted to
   * keep that function under the cyclomatic complexity cap.
   */
  function skipMcpFileSync(): boolean {
    return !deps.getSyncsToMcp() || !deps.getListingId() || deps.getTotalCount() === 0
  }

  /**
   * Map one listing entry onto its MCP mirror. Extracted from `buildMcpFileList`
   * for the same reason as `skipMcpFileSync`: every `?? null` coercion counts
   * toward that function's cyclomatic complexity cap.
   *
   * `PaneFileEntry` uses `null` for absent fields (post-Group-A wire format)
   * while `FileEntry` uses `undefined`, so `?? null` coerces across both.
   */
  function toMcpFileEntry(
    entry: Awaited<ReturnType<typeof getFileRange>>[number],
    inFlux: InFluxAnswer,
  ): PaneFileEntry {
    return {
      // A share row's description and a saved share's or a Servers row's facts ride as
      // locale-independent tokens (`mcp-row-name.ts`), so an agent reads what the row shows.
      name: mcpRowName(entry),
      path: entry.path,
      isDirectory: entry.isDirectory,
      size: entry.size ?? null,
      recursiveSize: entry.recursiveSize ?? null,
      modified: entry.modifiedAt ?? null,
      created: entry.createdAt ?? null,
      added: entry.addedAt ?? null,
      // The SAME per-row answer the file list's hourglass renders from, ❌ never
      // the raw `recursiveSizePending` field alone: that covers only this dir's
      // own draining writes, and misses the walk that is rewriting it, which is
      // exactly when the number is furthest from the truth.
      recursiveSizeUpdating: inFlux(entry),
      // The honest-sizes pair, so `cmdr://state` renders the same `≥` lower
      // bound and staleness the file list shows instead of passing a partial
      // total off as a settled one.
      recursiveSizeComplete: entry.recursiveSizeComplete ?? null,
      recursiveSizeStale: entry.recursiveSizeStale ?? null,
      recursivePhysicalSize: entry.recursivePhysicalSize ?? null,
      // Finder tags (filled visible-range-first by enrich_tags). Surface the
      // same dots the UI shows as a `[tags:…]` marker in cmdr://state.
      tags: entry.tags ?? [],
    }
  }

  /** Appends the kind's trailing action row when `reachesIt` and the mirrored window ends past it. */
  function withTrailingRow(
    files: PaneFileEntry[],
    range: VisibleRangePayload,
    where: { reachesIt: boolean },
  ): PaneFileEntry[] {
    const trailing = where.reachesIt ? deps.getTrailingEntry?.(range.end) : null
    if (trailing) files.push(trailing)
    return files
  }

  /**
   * A listing with no rows (a filter matching nothing) still shows its trailing action row, at
   * index 0. That branch mirrors no `..`, so only a parentless pane's index matches the screen.
   */
  function emptyListingMirrorsTrailingRow(): boolean {
    return deps.getSyncsToMcp() && deps.getListingId() !== '' && !deps.getHasParent()
  }

  function visibleRange(): VisibleRangePayload {
    return { start: deps.getVisibleRangeStart(), end: deps.getVisibleRangeEnd() }
  }

  /** Build file list for MCP state sync */
  async function buildMcpFileList(range = visibleRange()): Promise<PaneFileEntry[]> {
    const files: PaneFileEntry[] = []
    // A search-results pane's rows are already in the frontend, so they never go
    // through the listing cache. Same visible-range window and same row cap.
    const snapshotEntries = deps.getSnapshotEntries()
    if (snapshotEntries) {
      return snapshotMcpRows(snapshotEntries, range.start, range.end, MAX_MIRRORED_ROWS)
    }
    if (skipMcpFileSync()) return withTrailingRow(files, range, { reachesIt: emptyListingMirrorsTrailingRow() })

    const listingId = deps.getListingId()
    const hasParent = deps.getHasParent()
    const { includeHidden } = deps.rowState.capture()
    const totalCount = deps.getTotalCount()
    const { start: visibleRangeStart, end: visibleRangeEnd } = range
    const canonicalPath = deps.getCanonicalPath()

    // Calculate backend indices from visible range (frontend indices include "..")
    const backendStart = hasParent ? Math.max(0, visibleRangeStart - 1) : visibleRangeStart
    const backendEnd = hasParent ? Math.max(0, visibleRangeEnd - 1) : visibleRangeEnd

    // Include ".." entry if it's in the visible range
    if (hasParent && visibleRangeStart === 0) {
      // ❗ Listed even while the home folder is unknown (no canonical path): a missing first row
      // puts every other row one off its number, and a tool then acts on the neighbors.
      const parentPath = canonicalPath
        ? parentRowPath(deps.getParentLeadsTo(), canonicalPath)
        : (deps.getParentLeadsTo() ?? `${deps.getCurrentPath()}/..`)
      files.push({
        name: '..',
        path: parentPath,
        isDirectory: true,
        size: null,
        recursiveSize: null,
        modified: null,
        // The `..` row pushes no size, so there's nothing here that could move.
        recursiveSizeUpdating: null,
        recursiveSizeComplete: null,
        recursiveSizeStale: null,
        recursivePhysicalSize: null,
      })
    }

    // ONE call for the whole range, capped at `MAX_MIRRORED_ROWS`. A row at a
    // time was one IPC round trip each, and that is what wedged the app on a big
    // directory (`docs/notes/listing-row-fetch-quadratic-2026-08-22.md`).
    //
    // The count is also clamped to the cached `totalCount`, and a range that
    // comes back SHORT of it is the expected answer while a `directory-diff` is
    // mid-flight: the listing shrank under the count the frontend is iterating.
    // A short list is the right MCP state for that moment.
    const maxToFetch = Math.max(0, Math.min(backendEnd - backendStart, MAX_MIRRORED_ROWS, totalCount - backendStart))
    let fetched = 0
    if (maxToFetch > 0) {
      const range = await getFileRange(listingId, backendStart, maxToFetch, includeHidden)
      const inFlux = inFluxAnswerFor(deps.getVolumeId())
      for (const entry of range) files.push(toMcpFileEntry(entry, inFlux))
      fetched = range.length
    }
    // Last, right after the final entry: only when the window holds every entry up to it, so
    // its index in the mirror is its index on screen.
    return withTrailingRow(files, range, { reachesIt: backendStart + fetched === totalCount })
  }

  /**
   * The pane as it is now, around the `files` read for `range`. Synchronous: one revision throughout.
   * `rowRevision`: the rows' revision, or `null` when nobody checked that `files` are those rows.
   */
  function mirrorOf(files: PaneFileEntry[], range: VisibleRangePayload, rowRevision: number | null): PaneState {
    const hasParent = deps.getHasParent()
    const typeToJump = deps.getTypeToJump()
    // Rows on screen, `..` included. FilePane already folds the parent row and
    // the snapshot's own count into one derived, so this doesn't redo either.
    const effectiveTotal = deps.getRowCount()
    // Use actual visible range, clamped to valid bounds. A mirrored trailing action row is
    // one more row on screen past the entries, so the range reaches it too.
    const mirroredRows = effectiveTotal + (files.some((file) => file.action) ? 1 : 0)
    const loadedStart = Math.max(0, range.start)
    const loadedEnd = Math.min(mirroredRows, range.end)
    // Surface type-to-jump state so MCP-driven tests can assert it.
    // Only populated while a buffer or visible indicator exists:
    // keeps the YAML clean in the common case (no jump active).
    const typeToJumpInfo =
      typeToJump.indicatorVisible || typeToJump.buffer !== ''
        ? {
            buffer: typeToJump.buffer,
            indicatorVisible: typeToJump.indicatorVisible,
            indicatorStale: typeToJump.indicatorStale,
            lastMatchedName: deps.getLastJumpMatchedName(),
          }
        : null

    const sort = mcpSort()
    return {
      path: deps.getCurrentPath(),
      volumeId: deps.getVolumeId(),
      // PaneState (typed binding) wants `string | null`; the local var is
      // `string | undefined`. Coerce to satisfy the IPC contract.
      volumeName: deps.getVolumeName() ?? null,
      files,
      cursorIndex: deps.getCursorIndex(),
      viewMode: deps.getViewMode(),
      selection: deps.getSelection(),
      sortField: sort.field,
      sortOrder: sort.order,
      sortFallback: sort.fallback,
      // The ONE derivation the file list uses, so MCP row lines show its date.
      displayedDate: displayedDateColumn(deps.getEffectiveSortBy()),
      totalFiles: effectiveTotal,
      // Says whether `totalFiles` counts a `..` row. The backend's empty-pane
      // gate subtracts it before deciding there's nothing to act on, so a
      // parentless pane holding one file isn't read as an empty folder.
      hasParentRow: hasParent,
      loadedStart,
      loadedEnd,
      showHidden: deps.getShowHiddenFiles(),
      typeToJump: typeToJumpInfo,
      quickFilter: deps.getQuickFilterPattern() || null,
      listing: deps.getListing(),
      mountError: deps.getMountError?.() ?? null,
      rowRevision,
    }
  }

  /**
   * The pane's state with rows, selection, and cursor of ONE revision, or `null` when the folder
   * changed under the read. A tool turns the mirror's row numbers back into files, so rows read
   * a change ahead of the selection would name files nobody selected (#2260).
   */
  async function readMirror(): Promise<PaneState | null> {
    const range = visibleRange()
    const revision = deps.rowState.getRevision()
    // An agent passes the revision back with these row numbers, so it only goes out with its own rows.
    const paired = (files: PaneFileEntry[]) =>
      deps.rowState.getRevision() === revision ? mirrorOf(files, range, revision) : null
    // No backend rows to be a revision apart from: a search snapshot, an empty or loading listing.
    if (deps.getSnapshotEntries() !== null || skipMcpFileSync()) return paired(await buildMcpFileList(range))
    let mirror: PaneState | null = null
    await applyToCurrentRows(deps.rowState, {
      read: () => buildMcpFileList(range),
      apply: (files) => {
        mirror = paired(files)
      },
    })
    return mirror
  }

  /** Tools' flushes: how many started, and how many of those still run. */
  const flushes = { started: 0, running: 0 }

  /**
   * Pushes the pane's state, reading again for up to `settleMs` while the folder changes under it.
   * Answers whether the mirror now holds rows that match its selection and cursor.
   */
  async function push(settleMs: number, forTool: boolean): Promise<boolean> {
    // Gated on the `syncsToMcp` capability, supplied by FilePane's derived caps.
    // A search-results pane DOES sync: it is a real pane
    // an agent can move the cursor in and delete from, and while it pushed nothing
    // the store went on describing the directory the pane came from.
    if (!deps.getSyncsToMcp()) return true
    const update = deps.paneId === 'left' ? updateLeftPaneState : updateRightPaneState
    const deadline = Date.now() + settleMs
    const flushesBefore = flushes.started
    try {
      let mirror = await readMirror()
      while (!mirror && Date.now() + PRESS_RETRY_MS <= deadline) {
        await new Promise((resolve) => setTimeout(resolve, PRESS_RETRY_MS))
        mirror = await readMirror()
      }
      if (mirror) {
        await update(mirror)
        return true
      }
      // A folder that never holds still: rows a change off beat a mirror stuck on an old folder.
      const range = visibleRange()
      const files = await buildMcpFileList(range)
      // ❗ Unless a tool's flush ran meanwhile: the tool reads the mirror right after it, and these
      // rows may not be the ones its selection and cursor belong to.
      const overtaken = flushes.running > 0 || flushes.started !== flushesBefore
      if (forTool || !overtaken) await update(mirrorOf(files, range, null))
      return false
    } catch {
      // The listing went away mid-read, or the store refused. The next push has another go.
      return false
    }
  }

  /**
   * Sync pane state to Rust for MCP context tools.
   * Called when files load, cursor position changes, or view mode changes.
   */
  async function syncPaneStateToMcp(): Promise<void> {
    await push(BACKGROUND_SETTLE_MS, false)
  }

  /** The push a tool waits on. `false`: it mustn't act on the mirror's selection or cursor. */
  async function flushPaneStateToMcp(): Promise<boolean> {
    flushes.started++
    flushes.running++
    try {
      return await push(FLUSH_SETTLE_MS, true)
    } finally {
      flushes.running--
    }
  }

  return {
    skipMcpFileSync,
    buildMcpFileList,
    syncPaneStateToMcp,
    flushPaneStateToMcp,
  }
}
