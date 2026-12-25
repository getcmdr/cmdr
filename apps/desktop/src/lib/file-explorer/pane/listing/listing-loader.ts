/**
 * The listing loader for a file pane: the streaming directory-load pipeline plus
 * the per-pane generation + listingId token model that keeps a foreign (stale)
 * listing from landing in the wrong pane or overwriting a newer navigation.
 *
 * Lifted out of `FilePane.svelte` as the last (deliberately deferred, highest-
 * risk) cluster. Behavior-preserving: the streaming listeners, the
 * `pendingLoad` promise machinery, and the reset semantics are moved verbatim.
 *
 * Ownership (the surgical / getter-setter idiom, like `type-to-jump-controller`
 * owns its buffer but injects `cursorIndex`): the loader OWNS the orchestration
 * and the staleness machinery — the `loadGeneration` counter (its only two bump
 * sites, `loadDirectory` and `adoptListing`, both live here), `isDestroyed`, the
 * active listing's `loadedPath`, what the pane last showed (`lastShown`) and the
 * load in flight, the `unlisten*` handles, and the `pendingLoad`
 * resolver/rejecter. The pane's lifecycle `$state`
 * (`loading` / `listingId` / `totalCount` / `error` / `listingError` /
 * `openingFolder` / `loadingCount` / `loadingPhase` / `finalizingCount` / `volumeRootFromEvent` /
 * `lastSequence`) STAYS in `FilePane` (~60 non-loader read sites — selection,
 * stats, menu, MCP sync, markup, five sub-factory dep getters) and is read/
 * written through injected accessors.
 *
 * The staleness guard: every streaming listener's SYNCHRONOUS entry checks
 * `isEventForCurrentLoad(payload.listingId, captured, loadGeneration)`. Two async
 * tails (the `onListingError` `pathExistsChecked` continuation and
 * `handleListingComplete`'s post-`await findFileIndex` cursor write) run UNGUARDED
 * — this is current behavior and is preserved deliberately; do NOT add re-guards.
 */
import { tick } from 'svelte'
import type { ConnectionState } from '../../types'
import type { CloudDownload, ListingError, ListingPhase, StalledOn } from '#lib/ipc/bindings.js'
import type { BrowseUnlockRequest } from '../dialogs/dialog-props'
import type { CancelLoadingPayload, ListingLoad, LoadDirectoryArgs, SwapState, VolumeChangePayload } from '../types'
import {
  type Location,
  cancelListing,
  findFileIndex,
  findPathIndex,
  pathExistsChecked,
  probeSfxArchive,
  archiveWritability,
  resolvePathVolume,
  listDirectoryEnd,
  listDirectoryStart,
  onListingOpening,
  onListingStalled,
  onListingProgress,
  onListingReadComplete,
  onListingComplete,
  onListingError,
  onListingCancelled,
  shareParentFromWire,
  trackEvent,
  type ListingCompleteEvent,
  type UnlistenFn,
} from '#lib/tauri-commands/index.js'
import { resolveValidPath } from '../../navigation/path-resolution'
import { noteShareParent } from '../../network/share-parent-row.svelte'
import type { ListingTop } from '../navigate/top-folder-parent-pane.svelte'
import { noteShareListAccount } from '../../network/share-list-label'
import { restoredCursorIndex } from '../../navigation/history-cursor'
import type { HistoryCursor } from '../../navigation/navigation-history'
import { isAccessRefusal } from '#lib/error-messages/access-refusal.js'
import { evictPerPathIconsForDir } from '#lib/icon-cache.js'
import { cancelClickToRename } from '../../rename/rename-activation'
import { dismissTransientToastsForPane } from '#lib/ui/toast/index.js'
import { getAppLogger } from '#lib/logging/logger.js'
import type { ListingDirectorySortMode } from '#lib/settings/index.js'
import type { SortColumn, SortOrder } from '../../types'
import { basenameOf, type CanonicalPath, parentOf } from '#lib/path/canonical.js'
import type { ListViewAPI } from '../types'
import type { VolumeCapabilities } from '../volume/volume-capabilities'
import * as benchmark from '#lib/benchmark.js'
import { isEventForCurrentLoad } from './listing-token'
import { trackLiveListing, untrackLiveListing } from './listing-liveness'
import { beforeFirstDotDot, lastName } from '#lib/path/grammar.js'
import { addedArchiveOf, unconfirmedSfxArchiveOf } from '../volume/archive-paths'
import { rememberSfxArchive } from '../volume/confirmed-sfx-archives.svelte'
import { rememberArchiveWritability } from '../volume/confirmed-writable-archives.svelte'

const log = getAppLogger('fileExplorer')

/**
 * What a pending `navigateToPath` rejects with when a newer navigation takes
 * over before its listing lands. Expected control flow, not a failure: check it
 * with `instanceof`, ❌ never by its message.
 */
export class NavigationSuperseded extends Error {
  constructor() {
    super('Superseded by new navigation')
    this.name = 'NavigationSuperseded'
  }
}

/**
 * What a pending `navigateToPath` rejects with when its load is cancelled, by Escape
 * or by the backend. Expected control flow like `NavigationSuperseded`: check it with
 * `instanceof`, ❌ never by its message.
 */
export class NavigationCancelled extends Error {
  constructor() {
    super('Navigation cancelled')
    this.name = 'NavigationCancelled'
  }
}

/**
 * What a stalled listing waits on (`listing-stalled`): the mount under its folder, and, for a
 * listing inside an archive whose file is only in the cloud, that download, which the screen
 * says instead (getcmdr/cmdr#1934).
 */
export interface PaneStall {
  stalledOn: StalledOn
  cloudDownload: CloudDownload | null
}

export interface ListingLoaderDeps {
  paneId: 'left' | 'right'

  // Reactive reads (props + deriveds).
  getVolumeId: () => string
  getVolumePath: () => string
  /** The pane volume's session state: the deleted-path walk-up waits longer on a live one (`probeTimeoutMs`). */
  getConnectionState: () => ConnectionState | null | undefined
  getCurrentPath: () => string
  setCurrentPath: (path: string) => void
  getCanonicalPath: () => CanonicalPath | null
  getIncludeHidden: () => boolean
  getSortBy: () => SortColumn
  getSortOrder: () => SortOrder
  getDirectorySortMode: () => ListingDirectorySortMode
  getCaps: () => VolumeCapabilities
  getHasParent: () => boolean
  getIsMtpView: () => boolean
  getViewMode: () => string
  /** The pane wants its listing's Finder tags read (`paneWantsTags`), so the backend sweeps them. */
  getWantsTags: () => boolean
  getBriefListRef: () => ListViewAPI | undefined
  getFullListRef: () => ListViewAPI | undefined

  // Pane lifecycle `$state` — stays in FilePane, read/written through here.
  getListingId: () => string
  setListingId: (id: string) => void
  getLoading: () => boolean
  setLoading: (loading: boolean) => void
  getTotalCount: () => number
  setTotalCount: (count: number) => void
  /**
   * The hidden items an empty pane hides (`hiddenCount` on `listing-complete`), for its
   * empty state. Zero whenever the pane shows rows or hidden files.
   */
  getHiddenCount: () => number
  setHiddenCount: (count: number) => void
  /** The files the listing's archive holds and can't show (`unlistedCount` on `listing-complete`), zero outside one. */
  getUnlistedCount: () => number
  setUnlistedCount: (count: number) => void
  /**
   * The column the shown rows are ordered by (`null` before any listing landed).
   * Written only together with the rows it describes: a landed listing, a swap.
   */
  getEffectiveSortBy: () => SortColumn | null
  setEffectiveSortBy: (column: SortColumn | null) => void
  getLastSequence: () => number
  setLastSequence: (sequence: number) => void
  setError: (error: string | null) => void
  /** The typed error the pane shows, ❌ never its words: the pane renders them, so they follow a language switch. */
  setListingError: (error: ListingError | null) => void
  setOpeningFolder: (opening: boolean) => void
  /** What the folder waits on once its volume stopped answering mid-read (`listing-stalled`), or `null`;
   *  cleared by anything else heard for the load. */
  setStalled: (stall: PaneStall | null) => void
  setLoadingCount: (count: number | undefined) => void
  /** The work the listing does before its first entry (a backup's index load), or `null` while it only enumerates. */
  setLoadingPhase: (phase: ListingPhase | null) => void
  setFinalizingCount: (count: number | undefined) => void
  setVolumeRootFromEvent: (root: string | undefined) => void
  /**
   * What a listing (or a failed one) said about its folder's way up: whether it's the volume's
   * top, and where `..` leads out of it (`top-folder-parent-pane.svelte.ts`).
   */
  noteListingTop: (top: ListingTop) => void

  // Shared FilePane state the loader pokes (RAW setters — NOT the FilePaneAPI
  // `setCursorIndex`, which scrolls / ticks / syncs MCP; the loader does its own).
  getCursorIndex: () => number
  /** The name of the entry under the cursor, so a re-list of a lost listing keeps the cursor on it. */
  getCursorName: () => string | undefined
  setCursorIndexRaw: (index: number) => void
  /**
   * Takes the pending Back / Forward cursor restore when it's meant for `path`.
   * Clears it either way, so a restore never outlives the next load.
   */
  takeHistoryCursor: (path: string) => HistoryCursor | undefined
  clearEntryUnderCursor: () => void
  clearSyncStatusMap: () => void
  clearIndexStatusMap: () => void
  clearFolderCoverageMap: () => void
  clearSyncRetryTimer: () => void
  bumpCacheGeneration: () => void

  // Collaborators created in FilePane.
  selection: {
    clearSelection: () => void
    getSelectedIndices: () => number[]
    setSelectedIndices: (indices: number[]) => void
  }
  renameCancel: () => void
  /** Drops what a chain reported about the listing being left. */
  renameForgetChainReports: () => void
  jumpClear: () => void
  syncMcp: () => void
  fetchEntryUnderCursor: () => void
  fetchListingStats: () => void

  // Callbacks bubbled to the parent.
  onPathChange?: (path: string) => void
  /**
   * Takes the volume's own spelling of the listed directory as the pane's path,
   * re-spelling the tab and its history in place (`FilePane.adoptStoredPath`).
   */
  adoptStoredPath: (path: string) => void
  onVolumeChange?: (change: VolumeChangePayload) => void
  onMtpFatalError?: (error: string) => void
  onCancelLoading?: (cancelled: CancelLoadingPayload) => void
  /**
   * A locked container (a header-encrypted `-mhe=on` 7z, a restic repo) needs
   * its password even to LIST it. Fired on top of the fallback error pane, so the
   * parent can raise the browse-time password prompt. `retry` re-lists the SAME
   * directory (after the password is in the re-list succeeds); `wrongAttempt`
   * swaps the prompt copy after a rejected password.
   */
  onNeedsPassword?: (info: BrowseUnlockRequest) => void
}

export interface ListingLoader {
  loadDirectory: (args: LoadDirectoryArgs) => Promise<void>
  navigateToParent: () => Promise<boolean>
  navigateToPath: (args: LoadDirectoryArgs) => Promise<void>
  navigateToFallback: (validPath: string | null) => void
  handleCancelLoading: () => void
  whenLoadSettles: () => Promise<void>
  resetLoadingState: (errorMessage?: string, preserveTotalCount?: boolean, listingError?: ListingError | null) => void
  getSwapState: () => SwapState
  adoptListing: (state: SwapState) => void
  /**
   * The pane goes to rows that are no listing (search results): ends the listing or the load it had, and
   * drops the selection, whose row numbers name other files there.
   */
  leaveListing: () => void
  /** Full listing teardown for the owning component's `onDestroy`. */
  cleanup: () => void
}

export function createListingLoader(deps: ListingLoaderDeps): ListingLoader {
  // Track the current load operation to cancel outdated ones.
  let loadGeneration = 0
  // Set on unmount so the background Finder-tag sweep stops (it's a detached
  // async loop the listing-cancel machinery doesn't reach).
  let isDestroyed = false
  // The directory path of the currently active listing. Plain bookkeeping (not
  // reactive): used to evict this directory's per-path icons (`path:*` / `pkg:*`)
  // when the listing ends, so a folder re-iconed while away is re-detected next
  // time it's shown rather than served stale from the session cache.
  let loadedPath = ''
  // What the pane last showed: its last landed listing, the error screen included
  // (both land through `onPathChange`). A superseded or cancelled load never counts.
  // Per FilePane instance, and so per tab: a tab switch remounts the pane.
  let lastShown: Location | null = null
  // The load in flight, so a cancel can say what it stopped.
  let inFlight: ListingLoad | null = null
  // Streaming event listeners.
  let unlistenOpening: UnlistenFn | undefined
  let unlistenStalled: UnlistenFn | undefined
  let unlistenProgress: UnlistenFn | undefined
  let unlistenComplete: UnlistenFn | undefined
  let unlistenError: UnlistenFn | undefined
  let unlistenCancelled: UnlistenFn | undefined
  let unlistenReadComplete: UnlistenFn | undefined

  // Pending load completion resolver: used by navigateToPath to signal when the
  // listing is done. Set at the start of loadDirectory, resolved by
  // handleListingComplete / error / cancel handlers.
  let pendingLoadResolve: (() => void) | null = null
  let pendingLoadReject: ((reason: Error) => void) | null = null

  function resolvePendingLoad() {
    pendingLoadResolve?.()
    pendingLoadResolve = null
    pendingLoadReject = null
  }

  function rejectPendingLoad(reason: Error) {
    pendingLoadReject?.(reason)
    pendingLoadResolve = null
    pendingLoadReject = null
  }

  /**
   * Releases a listing the pane is walking away from: cancel the streaming read if
   * it's still running, then END it so the backend drops the cache entry and stops
   * its watcher.
   *
   * ❌ Never call `cancelListing` alone to abandon a listing. It only sets a flag the
   * backend checks atomically with its cache insert, so it wins the race only while
   * the listing hasn't landed yet; once it has, only `listDirectoryEnd` removes it
   * (`crates/cmdr-listing/src/operations.rs`). The gap leaks an entry AND an OS file
   * watch per abandoned navigation.
   */
  function abandonListing(listingId: string) {
    if (!listingId) return
    untrackLiveListing(listingId)
    void cancelListing(listingId)
    void listDirectoryEnd(listingId)
  }

  /**
   * Keeps the landed `listingId` alive against the backend's orphan reaper, and
   * re-lists the folder if the backend loses it anyway (`listing-liveness.ts`).
   * Called only once a listing has landed: a load in flight
   * also answers "gone" to a read that races its cache insert.
   */
  function trackLanded(listingId: string) {
    if (listingId)
      trackLiveListing(listingId, () => {
        relistLostListing(listingId)
      })
  }

  /**
   * The backend no longer holds the listing this pane shows, so its rows can't be
   * read and its watcher is gone. Re-list the same folder with the cursor on the
   * same entry; the selection doesn't survive, as on any re-list.
   */
  function relistLostListing(listingId: string) {
    if (isDestroyed || deps.getListingId() !== listingId) return
    void loadDirectory({ path: loadedPath || deps.getCurrentPath(), selectName: deps.getCursorName() })
  }

  function resetLoadingState(errorMessage?: string, preserveTotalCount = false, listingError?: ListingError | null) {
    if (errorMessage) deps.setError(errorMessage)
    deps.setListingError(listingError ?? null)
    // Tear the abandoned listing down BEFORE dropping our handle on it. Clearing
    // `listingId` alone strands the backend's listing-cache entry and its armed
    // OS watcher until the 6 h orphan reaper, because no later `loadDirectory`
    // can see the id to close it. `cancelListing` is NOT a substitute: it only
    // flips a cancel flag, and a listing that already landed in the cache ignores it.
    abandonListing(deps.getListingId())
    deps.setListingId('')
    if (!preserveTotalCount) {
      deps.setTotalCount(0)
      deps.setHiddenCount(0)
      deps.setUnlistedCount(0)
    }
    deps.setLoading(false)
    deps.setOpeningFolder(false)
    deps.setStalled(null)
    deps.setLoadingCount(undefined)
    deps.setLoadingPhase(null)
    deps.setFinalizingCount(undefined)
    // Reject pending load promise on error/cancel
    rejectPendingLoad(errorMessage ? new Error(errorMessage) : new NavigationCancelled())
  }

  /**
   * Navigates to a fallback path after the current path became invalid.
   *
   * The walk-up that produced `validPath` can leave the pane's volume behind, so
   * the target's OWNER decides where we land, not the pane's current volume id.
   * Skipping that re-resolution is what once stranded a pane: an SMB share
   * unmounted, the walk-up climbed from `/Volumes/<share>/sub` out to `/Volumes`
   * (which belongs to the ROOT volume), and listing it under the share's now-
   * unregistered id failed with "Volume not found" — permanently, since the poll
   * that triggered the walk-up sees the landed path exist and stops retrying.
   */
  function navigateToFallback(validPath: string | null) {
    const target = validPath ?? '~'
    // `~` and `/` are the walk-up's last-resort rungs: reaching one means the
    // pane's own volume root was unreachable. They're also not resolvable as-is
    // (`~` is expanded backend-side), so they route to the root volume directly.
    if (target === '~' || target === '/') {
      if (deps.getVolumeId() !== 'root' && deps.onVolumeChange) {
        log.info('Volume root unreachable, switching to root volume with path: {target}', { target })
        deps.onVolumeChange({ volumeId: 'root', volumePath: '/', targetPath: target, exact: true })
      } else {
        landOnFallback(target)
      }
      return
    }
    void resolvePathVolume(target).then(({ volume }) => {
      // An unresolvable owner (dead mount, statfs timeout) means we don't know
      // better than the pane's own volume, so land in place as before.
      if (volume && volume.id !== deps.getVolumeId() && deps.onVolumeChange) {
        log.info('Switching to volume {volumeId}, which owns the fallback path {target}', {
          target,
          volumeId: volume.id,
        })
        // `exact`: the walk's answer IS the landing. A root target would otherwise trade
        // itself for the volume's remembered folder, which may be the deleted one (#1341).
        deps.onVolumeChange({ volumeId: volume.id, volumePath: volume.path, targetPath: target, exact: true })
        return
      }
      landOnFallback(target)
    })
  }

  function landOnFallback(target: string) {
    deps.setCurrentPath(target)
    void loadDirectory({ path: target })
  }

  /**
   * The backend refuses a pane path holding a `..` (`src-tauri/src/wire_path.rs`), so one that slipped
   * in (a tab or history entry an older build stored) lands on the folder the `..` climbed out
   * of, ❌ never a dead pane showing the refusal. Answers whether it redirected.
   */
  function landedBeforeDotDot(path: string): boolean {
    const climbedFrom = beforeFirstDotDot(path)
    if (climbedFrom === path || beforeFirstDotDot(climbedFrom) !== climbedFrom) return false
    log.warn('A pane path held a `..`, landing on the folder before it: {path}', { path: climbedFrom })
    landOnFallback(climbedFrom)
    return true
  }

  /**
   * Asks the backend whether the `.exe` at `exe` is a self-extracting archive (`probeSfxArchive`:
   * bounded, at most 1 MiB once, remembered, 2 s at most) and remembers a hit. The listing would
   * probe it anyway; asking first costs nothing extra and also lets the backend route a listing of
   * the `.exe` itself, which on its own only reads the remembered verdict.
   */
  async function confirmSfxArchive(volumeId: string, exe: string): Promise<void> {
    try {
      if ((await probeSfxArchive(volumeId, exe, `sfx-listing-${crypto.randomUUID()}`)) === 'archive') {
        rememberSfxArchive(exe)
      }
    } catch {
      // No answer: the listing goes ahead and says what's wrong, if anything is.
    }
  }

  /**
   * Asks the backend how writes into `archive` go: an archive whose extension the person added,
   * which names no format, so the pane's write gate waits on the format the backend confirmed from
   * its bytes (`archiveWritability`). Asked on every load inside it, a refresh included, so a file
   * replaced under the same name is answered afresh (the backend reads its bytes once per file
   * identity, so a repeat costs a stat). Not awaited: the listing goes ahead, and the pane's write
   * affordances redraw when the answer lands (the store is reactive). Until then the last answer
   * stands, and with none the archive is read-only, the safe side.
   */
  async function confirmAddedArchiveWritability(volumeId: string, archive: string): Promise<void> {
    try {
      rememberArchiveWritability(volumeId, archive, await archiveWritability(volumeId, archive))
    } catch {
      // No answer: the last one stands.
    }
  }

  async function loadDirectory(args: LoadDirectoryArgs) {
    if (landedBeforeDotDot(args.path)) return
    await loadDirectoryAt(args)
  }

  async function loadDirectoryAt({ path, selectName, selectPath }: LoadDirectoryArgs) {
    // Cancel any active rename when navigating
    deps.renameCancel()
    cancelClickToRename()
    // Clear only THIS pane's stale transient feedback. App-global toasts (updater,
    // transfer, downloads, indexing) and the other pane's toasts survive, so a
    // background navigation (e.g. an SMB reconnect retry) can't wipe them.
    dismissTransientToastsForPane(deps.paneId)
    // A chain's running reports name files in the listing being left, so they go
    // with it: carried along they'd name a file that isn't on screen any more,
    // and pool reasons from directories, and volumes, with nothing to do with
    // each other. A re-list of the SAME directory (an SMB reconnect, a retry
    // after an error) keeps them, since the files they name are still here.
    if (path !== loadedPath) deps.renameForgetChainReports()
    // Directory change invalidates in-flight type-to-jump buffer (per plan § 6).
    deps.jumpClear()

    // Reset benchmark epoch for this navigation
    benchmark.resetEpoch()
    benchmark.logEventValue('loadDirectory CALLED', path)

    const volumeId = deps.getVolumeId()
    const listingId = deps.getListingId()

    // Debug logging for diagnosing concurrent list_directory calls
    log.debug(
      '[FilePane] loadDirectory called: paneId={paneId}, volumeId={volumeId}, path={loadPath}, selectName={selectName}, currentLoading={loading}, currentListingId={listingId}',
      // `loadPath`, ❌ never `path`: a pane opens folders, and one named `old.git` would log as a file with
      // that ending, which tells an agent reading the log view which folder it was.
      { paneId: deps.paneId, volumeId, loadPath: path, selectName, loading: deps.getLoading(), listingId },
    )

    // Reject any pending load from a previous navigation
    rejectPendingLoad(new NavigationSuperseded())

    // Increment generation to cancel any in-flight requests
    const thisGeneration = ++loadGeneration
    log.debug('[FilePane] loadDirectory: generation={generation}', { generation: thisGeneration })

    // Cancel any abandoned listing from previous navigation, and its event listeners
    if (listingId) log.debug('[FilePane] loadDirectory: cancelling previous listing {listingId}', { listingId })
    endListing()

    // Set loading state BEFORE starting IPC call
    // This ensures the UI shows the loading spinner immediately
    deps.setLoading(true)
    deps.setOpeningFolder(false)
    deps.setStalled(null)
    deps.setLoadingCount(undefined)
    deps.setLoadingPhase(null)
    deps.setFinalizingCount(undefined)
    deps.setError(null)
    deps.setListingError(null)
    deps.clearSyncStatusMap()
    deps.clearIndexStatusMap()
    deps.clearFolderCoverageMap()
    deps.clearSyncRetryTimer()
    deps.selection.clearSelection()
    deps.setTotalCount(0) // Reset to show empty list immediately
    deps.setHiddenCount(0)
    deps.setUnlistedCount(0)
    deps.clearEntryUnderCursor() // Clear old under-the-cursor entry info

    // Store the load for use in event handlers, and as the one a cancel would stop
    const loadPath = path
    const historyCursor = deps.takeHistoryCursor(path)
    const load: ListingLoad = { volumeId, path, selectName, selectPath, historyCursor }
    inFlight = load

    // Loading state is set synchronously above; Svelte will render it on the next
    // microtask. The IPC call below is non-blocking (spawns a background task and
    // returns immediately), so no double-RAF paint wait is needed.
    await tick()

    // A path inside an `.exe` this session never confirmed (a restored tab, history, Go to path):
    // ask before listing, so the pane's archive checks see the archive, and the backend has its
    // verdict before the listing routes. Enter's own probe already confirmed it on the usual way in.
    // Only such a path waits here, so every other load keeps its timing.
    const unconfirmedExe = unconfirmedSfxArchiveOf(path)
    if (unconfirmedExe !== null) {
      await confirmSfxArchive(volumeId, unconfirmedExe)
      if (thisGeneration !== loadGeneration) return
    }
    // An archive whose extension the person added says no format by name: ask whether its bytes
    // made it a writable zip, alongside the listing.
    const addedArchive = addedArchiveOf(path)
    if (addedArchive !== null) void confirmAddedArchiveWritability(volumeId, addedArchive)

    const includeHidden = deps.getIncludeHidden()

    try {
      // Generate listingId first and set up listeners BEFORE starting the streaming
      // This prevents a race condition where fast folders complete before listeners are ready
      const newListingId = crypto.randomUUID()
      deps.setListingId(newListingId)
      loadedPath = path
      deps.setLastSequence(0)
      const captured = { listingId: newListingId, generation: thisGeneration }

      // Register all event listeners in parallel (no ordering dependency between them)
      ;[
        unlistenOpening,
        unlistenStalled,
        unlistenProgress,
        unlistenReadComplete,
        unlistenComplete,
        unlistenError,
        unlistenCancelled,
      ] = await Promise.all([
        onListingOpening((payload) => {
          if (isEventForCurrentLoad(payload.listingId, captured, loadGeneration)) {
            deps.setOpeningFolder(true)
          }
        }),
        // The volume went quiet mid-read. The backend keeps waiting and retrying
        // (`crates/cmdr-listing/src/stall.rs`), so this only changes what the pane
        // SAYS: the load stays in flight and lands through the handlers below.
        onListingStalled((payload) => {
          if (isEventForCurrentLoad(payload.listingId, captured, loadGeneration)) {
            deps.setStalled({ stalledOn: payload.stalledOn, cloudDownload: payload.cloudDownload })
            deps.syncMcp()
          }
        }),
        onListingProgress((payload) => {
          if (isEventForCurrentLoad(payload.listingId, captured, loadGeneration)) {
            deps.setStalled(null)
            deps.setLoadingCount(payload.loadedCount)
            deps.setLoadingPhase(payload.phase)
          }
        }),
        onListingReadComplete((payload) => {
          if (isEventForCurrentLoad(payload.listingId, captured, loadGeneration)) {
            deps.setStalled(null)
            deps.setFinalizingCount(payload.totalCount)
          }
        }),
        onListingComplete((payload) => {
          if (isEventForCurrentLoad(payload.listingId, captured, loadGeneration)) {
            void handleListingComplete(payload, load)
          }
        }),
        onListingError((payload) => {
          if (isEventForCurrentLoad(payload.listingId, captured, loadGeneration)) {
            // The error screen's way up: a failed server top folder still says where `..` leads.
            deps.noteListingTop({ path: loadPath, parent: payload.topFolderParent })
            // One line per failed listing, with the typed reason, so a log says why.
            const reason = payload.error?.reason
            log.debug('Listing {listingId} on {volumeId} ended in error: {reason}', {
              listingId: payload.listingId,
              volumeId,
              reason: reason?.reason ?? 'untyped',
            })

            // Shows the failed listing and records it in history so Cmd+[ goes
            // back one step, not two. The success path pushes via the
            // `onPathChange` call in `handleListingComplete`; without this an
            // error pane would be visible but absent from history, so Back
            // would skip over it. `pushPath` deduplicates same-path retries. The
            // error screen is what the pane shows now, so a later cancel returns here.
            const showListingError = () => {
              resetLoadingState(payload.message, false, payload.error)
              lastShown = { volumeId, path: loadPath }
              deps.onPathChange?.(loadPath)
              // An agent reads the error screen, not an empty folder (`cmdr://state`'s `listing:`).
              deps.syncMcp()
            }

            // Access refused (the OS, a share, a server, a phone): the folder IS there,
            // so this is final, like the two cases below. ❌ Never the existence probe:
            // a backend may not be able to stat a folder it may not read, and its "no"
            // walked the pane to the parent as if the folder were deleted (#1018).
            // Ahead of the MTP arm too: a phone refusing `Android/data` is still attached.
            if (isAccessRefusal(reason)) {
              log.info('Listing of {loadPath} refused access, showing it in place', { loadPath })
              showListingError()
              return
            }

            // For MTP volumes, trigger fallback on error (device likely disconnected)
            if (deps.getIsMtpView()) {
              resetLoadingState(payload.message)
              log.warn('MTP listing error, triggering fallback: {error}', {
                error: payload.message,
              })
              deps.onMtpFatalError?.(payload.message)
              return
            }

            // A locked container (a header-encrypted archive, a restic repo) needs
            // its password even to LIST it.
            // Raise the browse-time password prompt ON TOP of the fallback
            // error pane: on submit `retry` re-lists this same path (which now
            // succeeds); on cancel the prompt closes and the "This archive
            // needs a password" pane stays put (the user simply doesn't get in).
            //
            // ⚠️ Answered BEFORE the existence probe below, not inside it. That
            // probe resolves through the same archive volume, which can't say
            // whether an inner path exists without the password either (once it
            // answered "gone", and the walk-up took the pane back out of the
            // archive before anyone could be asked for the password). The typed
            // reason is definitive; ❌ don't make it wait on a probe that
            // cannot answer.
            if (reason?.reason === 'archiveNeedsPassword') {
              showListingError()
              deps.onNeedsPassword?.({
                volumeId: deps.getVolumeId(),
                path: loadPath,
                container: reason.container,
                wrongAttempt: reason.wrongAttempt,
                retry: () => {
                  void loadDirectory({ path: loadPath })
                },
              })
              return
            }

            // A phone or server nobody has connected yet: nothing was deleted, and the
            // existence probe below can only answer "couldn't tell" there, so it would
            // cost a round trip and end in this same refusal. Definitive, like the
            // password case above.
            // An archive past Cmdr's limits is there, and the probe resolves inside it, so it
            // would read the whole archive a second time before this screen could say so.
            if (reason?.reason === 'notConnected' || reason?.reason === 'archiveTooLarge') {
              showListingError()
              return
            }

            // Check whether the path was deleted, and walk up, asking the volume THIS
            // load listed (`volumeId`, captured at the start), ❌ never a live read
            // here: without an id the backend asks the boot disk, which says "gone"
            // for every `adb://` or `sftp://` path. The checked variant keeps a
            // connection blip's "false" from reading as "deleted".
            void pathExistsChecked(loadPath, volumeId).then(({ data: exists, timedOut }) => {
              if (!exists && !timedOut) {
                void resolveValidPath(loadPath, {
                  volumeRoot: deps.getVolumePath(),
                  volumeId,
                  connectionState: deps.getConnectionState(),
                  // A root that doesn't answer in time is a slow drive, not a gone one:
                  // stay on it and show this error, ❌ never `~` on another volume.
                  keepSilentVolume: true,
                }).then((validPath) => {
                  // ❗ A walk-up that lands back on the path that just failed (a
                  // volume's own root, a silent one included) or nowhere at all has
                  // nothing better to offer: navigating would re-list the same failure, forever.
                  if (validPath === null || validPath === loadPath) {
                    showListingError()
                    return
                  }
                  log.info('Listing error for deleted path, navigating to valid parent: {loadPath}', { loadPath })
                  navigateToFallback(validPath)
                })
              } else {
                // Path exists, or we couldn't tell: show the original listing error
                showListingError()
              }
            })
          }
        }),
        onListingCancelled((payload) => {
          if (isEventForCurrentLoad(payload.listingId, captured, loadGeneration)) {
            // Cancellation handled by onCancelLoading callback
            resetLoadingState(undefined, true)
          }
        }),
      ])

      // Now start streaming listing - listeners are already set up
      benchmark.logEvent('IPC listDirectoryStart CALL')
      log.debug('[FilePane] calling listDirectoryStart: volumeId={volumeId}, path={loadPath}, listingId={listingId}', {
        volumeId,
        loadPath,
        listingId: newListingId,
      })
      const result = await listDirectoryStart(
        volumeId,
        path,
        includeHidden,
        deps.getSortBy(),
        deps.getSortOrder(),
        newListingId,
        deps.getDirectorySortMode(),
        // The pane's tag wants ride the open, so the backend starts its sweep (or the Tags-sort
        // hold) without a second call. `FilePane` pushes later changes (`set_listing_wants`).
        { tags: deps.getWantsTags() },
      )
      benchmark.logEventValue('IPC listDirectoryStart RETURNED', result.listingId)
      log.debug('[FilePane] listDirectoryStart returned: status={status}', {
        status: JSON.stringify(result.status),
      })

      // Check if this load was cancelled while we were starting
      if (thisGeneration !== loadGeneration) {
        // Tear the abandoned listing down. The superseding load can't do it for us:
        // it read `listingId` before this start returned, so a listing that landed
        // in the backend cache afterwards is invisible to everyone but this line.
        abandonListing(newListingId)
        return
      }
    } catch (e) {
      if (thisGeneration !== loadGeneration) return
      resetLoadingState(e instanceof Error ? e.message : String(e))
    }
  }

  /** Where a Back / Forward landing's remembered cursor sits in the listing that just landed. */
  async function historyCursorIndex(cursor: HistoryCursor, totalCount: number, includeHidden: boolean) {
    const parentRow = deps.getHasParent() ? 1 : 0
    let foundRowIndex: number | undefined
    if (cursor.rowPath !== undefined) {
      const name = lastName(cursor.rowPath)
      const found = await findFileIndex(deps.getListingId(), name, includeHidden)
      if (found !== null) foundRowIndex = found + parentRow
    }
    return restoredCursorIndex(cursor, foundRowIndex, totalCount + parentRow)
  }

  /**
   * Where a landed listing puts its cursor: on the row the load named (by name, or by PATH where the rows' names
   * aren't what the pane left by: the Servers list), else on a history entry's remembered row, else on the first.
   */
  async function landingCursorIndex(load: ListingLoad, totalCount: number, includeHidden: boolean): Promise<number> {
    const parentRow = deps.getHasParent() ? 1 : 0
    if (load.selectName) {
      const found = await findFileIndex(deps.getListingId(), load.selectName, includeHidden)
      return found === null ? 0 : found + parentRow
    }
    if (load.selectPath) {
      const found = await findPathIndex(deps.getListingId(), load.selectPath, includeHidden)
      return found === null ? 0 : found + parentRow
    }
    if (load.historyCursor) return historyCursorIndex(load.historyCursor, totalCount, includeHidden)
    return 0
  }

  // Handle listing completion event
  async function handleListingComplete(payload: ListingCompleteEvent, load: ListingLoad) {
    benchmark.logEventValue('listing-complete received, totalCount', payload.totalCount)
    trackLanded(deps.getListingId())
    // ❗ FIRST, before the count, the cursor, and the end of loading: a share's top-folder
    // listing says where its `..` leads (#1238), and `hasParent` reads it synchronously, so
    // the row is in the rows' first frame (no late insert shifting every index by one) and
    // the cursor below counts it. It also replaces a `null` asked before the mount was up.
    if (payload.shareParent) noteShareParent(load.volumeId, shareParentFromWire(payload.shareParent))
    // With it, Rust's "top of the volume" and where `..` leads out of it: `hasParent` reads both.
    deps.noteListingTop({
      path: payload.storedPath ?? load.path,
      atVolumeTop: payload.atVolumeTop,
      parent: payload.topFolderParent,
    })
    // A server's share list says who it signed in as, for the path bar's account.
    if (payload.shareListAccount) noteShareListAccount(load.path, payload.shareListAccount)
    deps.setTotalCount(payload.totalCount)
    deps.setHiddenCount(payload.hiddenCount)
    deps.setUnlistedCount(payload.unlistedCount)
    // With the count, before any await: the rows that land now are in this column's
    // order, and the rows still on screen until then keep the column they were in.
    deps.setEffectiveSortBy(payload.effectiveSortBy)
    deps.setVolumeRootFromEvent(payload.volumeRoot)

    const includeHidden = deps.getIncludeHidden()

    deps.setCursorIndexRaw(await landingCursorIndex(load, payload.totalCount, includeHidden))

    deps.setLoading(false)
    deps.setOpeningFolder(false)
    deps.setStalled(null)
    deps.setLoadingCount(undefined)
    deps.setLoadingPhase(null)
    deps.setFinalizingCount(undefined)
    benchmark.logEvent('loading = false (UI can render)')

    // A foreign spelling (typed, kernel-mount-carried) the volume stores another way: take the stored one.
    const storedPath = payload.storedPath
    const landedPath = typeof storedPath === 'string' ? storedPath : load.path
    if (landedPath !== load.path) {
      loadedPath = landedPath
      deps.adoptStoredPath(landedPath)
    }

    // NOW push to history (only on successful completion)
    lastShown = { volumeId: load.volumeId, path: landedPath }
    deps.onPathChange?.(landedPath)

    // PII-free analytics: a navigation landed. Only the volume KIND enum crosses; never the path.
    void trackEvent('pane_navigated', { volume_kind: deps.getCaps().kind })

    // Fetch entry under the cursor for SelectionInfo
    deps.fetchEntryUnderCursor()

    // Fetch listing stats for SelectionInfo
    deps.fetchListingStats()

    // Resolve pending load promise (for MCP round-trips waiting on directory load)
    resolvePendingLoad()

    // Sync state to MCP for context tools
    deps.syncMcp()

    // Scroll to cursor after DOM updates
    void tick().then(() => {
      const listRef = deps.getViewMode() === 'brief' ? deps.getBriefListRef() : deps.getFullListRef()
      listRef?.scrollToIndex(deps.getCursorIndex())
    })
  }

  // Escape during a load (routed from `key-dispatch.ts`): stop the listing, settle an
  // awaiting `navigateToPath` as cancelled BEFORE the parent's return trip could read
  // as superseding it, and hand the parent what stopped and what the pane last showed.
  function handleCancelLoading() {
    if (!deps.getLoading() || !deps.getListingId() || !inFlight) return

    // Cancel the Rust-side operation
    void cancelListing(deps.getListingId())
    rejectPendingLoad(new NavigationCancelled())

    deps.onCancelLoading?.({ cancelled: inFlight, lastShown })
  }

  // Navigate to a specific path with optional item selection (used when cancelling navigation).
  // Returns a Promise that resolves when the directory listing completes, or rejects on error.
  function navigateToPath({ path, selectName }: LoadDirectoryArgs): Promise<void> {
    deps.setCurrentPath(path)
    // Start loadDirectory first: it rejects any previous pending load
    void loadDirectory({ path, selectName })
    // Then set up our promise (after the previous one was rejected)
    const landed = new Promise<void>((resolve, reject) => {
      pendingLoadResolve = resolve
      pendingLoadReject = (reason: Error) => {
        // Every outcome is marked handled: a newer navigation or a cancel is expected, and a
        // listing error is already on screen as the pane's error state. A caller that fires
        // and forgets (the cancel flow's return trip, a `navigate()` whose `settled` nobody
        // reads) raises no unhandled rejection, which would log the raw listing message under
        // `FE:uncaught`. One that awaits still gets the error.
        void landed.catch(() => {})
        reject(reason)
      }
    })
    return landed
  }

  async function navigateToParent(): Promise<boolean> {
    // At the volume's root (Rust's answer, `has-parent.ts`): ❌ never a compare of the path with
    // the volume's, whose spellings drift (`s3://k@h:443` beside `s3://k@h:443/`).
    if (!deps.getHasParent()) return false
    const canonical = deps.getCanonicalPath()
    if (!canonical) return false // userHomePath not resolved yet
    const currentFolderName = basenameOf(canonical)
    const parentPath = parentOf(canonical)

    deps.setCurrentPath(parentPath)
    // Note: onPathChange is called in listing-complete handler after successful load
    await loadDirectory({ path: parentPath, selectName: currentFolderName })
    return true
  }

  /**
   * Returns a promise that resolves when the current load (if any) settles.
   * Used by `moveCursor` (and any other callers that need a stable `listingId`)
   * to avoid the race where the FE has set a fresh `listingId` but
   * `list_directory_start_streaming` hasn't yet inserted the listing into the
   * backend's listing cache. Wraps the existing `pendingLoadResolve` hook so we
   * don't introduce a second promise track: if no load is in flight, resolves
   * immediately.
   */
  function whenLoadSettles(): Promise<void> {
    if (!deps.getLoading()) return Promise.resolve()
    return new Promise<void>((resolve) => {
      // Chain onto the existing resolver / rejecter so we don't disturb
      // a pending `navigateToPath` caller already waiting on the load.
      const prevResolve = pendingLoadResolve
      const prevReject = pendingLoadReject
      pendingLoadResolve = () => {
        prevResolve?.()
        resolve()
      }
      pendingLoadReject = (reason: Error) => {
        prevReject?.(reason)
        resolve() // We treat reject as "load is no longer in flight"; caller checks isLoading.
      }
    })
  }

  function getSwapState(): SwapState {
    return {
      currentPath: deps.getCurrentPath(),
      listingId: deps.getListingId(),
      totalCount: deps.getTotalCount(),
      hiddenCount: deps.getHiddenCount(),
      unlistedCount: deps.getUnlistedCount(),
      effectiveSortBy: deps.getEffectiveSortBy(),
      cursorIndex: deps.getCursorIndex(),
      selectedIndices: deps.selection.getSelectedIndices(),
      lastSequence: deps.getLastSequence(),
    }
  }

  function adoptListing(state: SwapState): void {
    // Cancel any in-flight loads
    loadGeneration++

    // Set currentPath first so the initialPath $effect sees newPath === curPath and skips reload
    deps.setCurrentPath(state.currentPath)

    // Adopt the listing identity, and its liveness: the other pane tracked it until now
    deps.setListingId(state.listingId)
    loadedPath = state.currentPath
    trackLanded(state.listingId)
    deps.setTotalCount(state.totalCount)
    deps.setHiddenCount(state.hiddenCount)
    deps.setUnlistedCount(state.unlistedCount)
    deps.setEffectiveSortBy(state.effectiveSortBy)
    deps.setLastSequence(state.lastSequence)

    // Restore cursor and selection
    deps.setCursorIndexRaw(state.cursorIndex)
    deps.selection.setSelectedIndices(state.selectedIndices)

    // Force virtual list to re-fetch visible range from (now-swapped) cache
    deps.bumpCacheGeneration()

    // Clear loading/error state
    deps.setLoading(false)
    deps.setError(null)

    // Re-fetch entry under cursor and listing stats for SelectionInfo
    deps.fetchEntryUnderCursor()
    deps.fetchListingStats()

    // Sync state to MCP
    deps.syncMcp()

    // Scroll to cursor position
    void tick().then(() => {
      const listRef = deps.getViewMode() === 'brief' ? deps.getBriefListRef() : deps.getFullListRef()
      listRef?.scrollToIndex(state.cursorIndex)
    })
  }

  function cleanup(): void {
    // Stop the background Finder-tag sweep if one is mid-flight.
    isDestroyed = true
    // Clean up listing
    const listingId = deps.getListingId()
    if (listingId) {
      untrackLiveListing(listingId)
      void cancelListing(listingId)
      void listDirectoryEnd(listingId)
      evictPerPathIconsForDir(loadedPath)
    }
    unlistenOpening?.()
    unlistenStalled?.()
    unlistenProgress?.()
    unlistenReadComplete?.()
    unlistenComplete?.()
    unlistenError?.()
    unlistenCancelled?.()
  }

  /** Abandons the pane's listing (its per-path icons evicted) and drops its event listeners. */
  function endListing(): void {
    const listingId = deps.getListingId()
    if (listingId) {
      abandonListing(listingId)
      evictPerPathIconsForDir(loadedPath)
      deps.setListingId('')
      loadedPath = ''
      deps.setLastSequence(0)
    }
    unlistenOpening?.()
    unlistenStalled?.()
    unlistenProgress?.()
    unlistenReadComplete?.()
    unlistenComplete?.()
    unlistenError?.()
    unlistenCancelled?.()
  }

  function leaveListing(): void {
    // `NavigationSuperseded` settles whoever waits on a load still in flight; the generation drops its answers.
    rejectPendingLoad(new NavigationSuperseded())
    loadGeneration++
    inFlight = null
    endListing()
    deps.selection.clearSelection()
    deps.setTotalCount(0)
    deps.setHiddenCount(0)
    deps.setUnlistedCount(0)
    deps.setLoading(false)
    deps.setOpeningFolder(false)
    deps.setStalled(null)
    deps.setLoadingCount(undefined)
    deps.setLoadingPhase(null)
    deps.setFinalizingCount(undefined)
  }

  return {
    loadDirectory,
    navigateToParent,
    navigateToPath,
    navigateToFallback,
    handleCancelLoading,
    whenLoadSettles,
    resetLoadingState,
    getSwapState,
    adoptListing,
    leaveListing,
    cleanup,
  }
}
