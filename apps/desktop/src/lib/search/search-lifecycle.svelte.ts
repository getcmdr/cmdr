/**
 * The Search-only lifecycle around a dialog session, and the readiness questions it
 * answers while the session lasts.
 *
 * On mount: subscribe to `search-index-ready`, ask the backend to pre-load root's arena,
 * and fetch the system-dir exclude list for the tooltip. On destroy: release the index
 * (naming the one run a pane is still being fed by) and drop the listener.
 *
 * In between it owns the gate: **"is the volume this run will land on worth waiting
 * for?"**, not "is root loaded". The rationale for each of the gate's three inputs, and
 * the one known gap (a root pre-load that fails to read its DB emits nothing, so the
 * dialog stays on "Loading index…" for the session), are in `DETAILS.md` § The readiness
 * gate is per target.
 *
 * Selection has none of this: no whole-drive index, so no gate and no lifecycle.
 */

import {
  prepareSearchIndex,
  releaseSearchIndex,
  getSystemDirExcludes,
  onSearchIndexReady,
  type UnlistenFn,
} from '#lib/tauri-commands/index.js'
import { isVolumeScanning, getEntriesScanned, ROOT_VOLUME_ID } from '#lib/indexing/index.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { isTargetIndexReady } from './coverage-note'
import { buildSystemDirExcludeTooltip } from './system-dir-tooltip'
import {
  getDateFilter,
  getIsIndexAvailable,
  getMode,
  getPendingIndexVolumeId,
  getQuery,
  getScope,
  getSkipIndex,
  getSizeFilter,
  getVolumeEntryCount,
  isVolumeIndexReady,
  markVolumeIndexReady,
  searchQueryState,
  setIsIndexAvailable,
  setPendingIndexVolumeId,
} from './search-state.svelte'

export interface SearchLifecycleDeps {
  /** The ONE volume this session covers: the focused pane's current volume. */
  getSearchVolumeId: () => string
  /**
   * The run this dialog handed to a pane, or `null`. Read at teardown, because the close
   * must spare exactly that run: `release_search_index` cancels every run BUT the one it
   * names, and a `null` here kills the walk the instant the pane appears.
   */
  getHandedOffRunId: () => string | null
  /**
   * Whether a live run THIS dialog started is still going. ❌ Not the session's
   * `isSearching`: that outlives a dialog whose walk went to a pane.
   */
  hasRunInFlight: () => boolean
}

export interface SearchLifecycle {
  /** QueryDialog's `onMount` hook. */
  setup: () => Promise<void>
  /** QueryDialog's `onDestroy` hook. */
  teardown: () => void
  /** The volume this run will land on, or `null` when only the backend can say. */
  readonly targetVolumeId: string | null
  /** Whether a search may run now. */
  readonly isIndexReady: boolean
  /** The target's own indexed entry count: 0 (so the empty state stays quiet) until its arena lands. */
  readonly indexEntryCount: number
  /** Whether the backend can answer at all: a failed `prepare` turns this off until one gets through, asked on each open. */
  readonly isIndexAvailable: boolean
  /** Whether the LOCAL index is still being built, and how far it has got. */
  readonly scanning: boolean
  readonly entriesScanned: number
  /** The "hide boring folders" tooltip; the default until the exclude list arrives. */
  readonly systemDirExcludeTooltip: string
}

export function createSearchLifecycle(deps: SearchLifecycleDeps): SearchLifecycle {
  // Index-readiness listener cleanup. Search-specific (Selection has no whole-drive index).
  let unlistenReady: UnlistenFn | undefined

  // System-dir exclude tooltip (populated async on mount; renders the full exclude list).
  let systemDirExcludeTooltip = $state(tString('search.systemDirExclude.default'))

  /**
   * An unset scope resolves to the focused pane's folder, which is on the pane's own
   * volume — that's the default and the common case. A scope the user typed or clicked
   * in can point anywhere, and routing a path to a volume is the backend's job (an SMB
   * id keys on the address; cloud drives route to `root`), so the honest answer here is
   * "unknown", which `isTargetIndexReady` reads as "run it".
   */
  const targetVolumeId = $derived(getScope().trim() === '' ? deps.getSearchVolumeId() : null)

  /**
   * PER TARGET: waiting is only right while a pre-load for THIS volume is in flight.
   * Gating on root instead left a machine with no root index unable to search at all,
   * since no `search-index-ready` was ever coming.
   */
  const isIndexReady = $derived(
    isTargetIndexReady({
      targetVolumeId,
      isVolumeReady: isVolumeIndexReady,
      pendingVolumeId: getPendingIndexVolumeId(),
    }),
  )
  const indexEntryCount = $derived(targetVolumeId === null ? 0 : getVolumeEntryCount(targetVolumeId))
  const isIndexAvailable = $derived(getIsIndexAvailable())
  // Search reads the LOCAL index, so its "building index" state keys on `root`
  // only — a network (SMB/MTP) scan must not flip the label while root's
  // `entriesScanned` stays 0.
  const scanning = $derived(isVolumeScanning(ROOT_VOLUME_ID))
  const entriesScanned = $derived(getEntriesScanned())

  /** The last volume a warm was requested for, so a re-render doesn't re-ask. */
  let warmedVolumeId: string | null = null

  /**
   * `volumeId`'s gate opened: run what the person already typed, when that's the volume
   * they're searching (filename/regex only; AI mode always waits for an explicit Enter /
   * ⌘Enter). Goes through the `runOnMount` flag; QueryDialog's effect dispatches it.
   *
   * A search already running stays as it is: it started before the gate shut, and the backend
   * waits for the load inside it. ❌ Never restart it: a second run reads as the person
   * changing the question, which cancels quick find's move into the pane. And with "Don't use the
   * index" on, only Enter searches.
   */
  function runGatedSearch(volumeId: string): void {
    if (volumeId !== targetVolumeId || getMode() === 'ai' || getSkipIndex() || deps.hasRunInFlight()) return
    if (getQuery().trim() || getSizeFilter() !== 'any' || getDateFilter() !== 'any') {
      searchQueryState.setRunOnMount(true)
    }
  }

  /**
   * Ask the backend to load `volumeId`'s arena, and record what came back.
   *
   * `loading` is the backend's promise that a `search-index-ready` event is coming;
   * without it a machine with no index for this volume would wait for one that never
   * arrives and never search at all.
   */
  async function warmVolume(volumeId: string): Promise<void> {
    if (warmedVolumeId === volumeId) return
    warmedVolumeId = volumeId
    // Still on record as loading from an earlier dialog, which closed before the ready event
    // it was listening for. So this dialog's gate was shut when it mounted, and the run
    // asked for then was dropped.
    const wasGated = getPendingIndexVolumeId() === volumeId
    try {
      const result = await prepareSearchIndex(volumeId)
      // An earlier one may have thrown, and that word outlives its dialog.
      setIsIndexAvailable(true)
      if (result.ready) {
        markVolumeIndexReady(volumeId, result.entryCount)
        setPendingIndexVolumeId(null)
        // The load is over, so no ready event is coming to run it.
        if (wasGated) runGatedSearch(volumeId)
      } else {
        setPendingIndexVolumeId(result.loading ? volumeId : null)
      }
    } catch {
      // Index not available: indexing disabled, not started, or backend unavailable.
      warmedVolumeId = null
      setPendingIndexVolumeId(null)
      setIsIndexAvailable(false)
    }
  }

  /**
   * Switching the focused pane to another volume mid-dialog warms THAT volume, so a
   * NAS loads while the user is still typing rather than inside the search that needs
   * it. Loads are single-flighted per volume in `volumes.rs`, so a re-entrant call
   * while one is in flight waits for it instead of reading the database twice.
   */
  $effect(() => {
    const target = targetVolumeId
    if (target !== null && target !== warmedVolumeId) void warmVolume(target)
  })

  async function setup(): Promise<void> {
    // Listen for a volume's arena landing. The event NAMES its volume, so readiness
    // is recorded per volume and only the search that targets that one un-gates.
    unlistenReady = await onSearchIndexReady((volumeId: string, entryCount: number) => {
      markVolumeIndexReady(volumeId, entryCount)
      if (getPendingIndexVolumeId() === volumeId) setPendingIndexVolumeId(null)
      runGatedSearch(volumeId)
    })

    // Warm whichever volume this dialog session will actually search, falling back to
    // root when the scope can't be resolved here (the backend routes those).
    await warmVolume(targetVolumeId ?? ROOT_VOLUME_ID)

    getSystemDirExcludes()
      .then((dirs) => {
        systemDirExcludeTooltip = buildSystemDirExcludeTooltip(dirs, tString('search.systemDirExclude.heading'))
      })
      .catch(() => {})
  }

  function teardown(): void {
    // A handed-off walk is the one run the close must NOT stop: its results are in
    // a pane and still growing. Every other run in flight is a query nobody is
    // reading any more.
    releaseSearchIndex(deps.getHandedOffRunId()).catch(() => {})
    unlistenReady?.()
    unlistenReady = undefined
  }

  return {
    setup,
    teardown,
    get targetVolumeId() {
      return targetVolumeId
    },
    get isIndexReady() {
      return isIndexReady
    },
    get indexEntryCount() {
      return indexEntryCount
    },
    get isIndexAvailable() {
      return isIndexAvailable
    },
    get scanning() {
      return scanning
    },
    get entriesScanned() {
      return entriesScanned
    },
    get systemDirExcludeTooltip() {
      return systemDirExcludeTooltip
    },
  }
}
