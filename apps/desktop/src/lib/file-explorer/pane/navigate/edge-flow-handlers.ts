/**
 * The five recovery / fallback navigation edge-flows, lifted out of
 * `DualPaneExplorer`. Each does its flow-specific async orchestration (resolve
 * the default volume, clear `tab.unreachable`, refresh volumes, re-anchor DOM
 * focus) and routes the actual state change through `navigate({ source:
 * 'fallback' | 'cancel' })`. None carries a direct `saveAppStatus` /
 * `saveTabsForPaneSide` call — the store mutation `navigate()`'s commit makes
 * drives the persistence subscriber (A5).
 *
 * Two byte-for-byte behaviors the fold preserves (see `pane/DETAILS.md` § "The
 * five edge-flow handlers fold onto navigate()"):
 *
 * - **History-push asymmetry.** MTP-fatal / retry / open-home push a history
 *   entry (default `pushHistory`); the volume-unmount redirect does NOT
 *   (`pushHistory: false`), so ejecting a volume can't inject a spurious Back
 *   target. Unmount redirects EACH affected pane independently (left and right).
 * - **Per-source focus.** `shiftsFocus(source)` in `navigate.ts` owns the rule;
 *   the `'fallback'` / `'cancel'` flows only re-anchor DOM focus on the container
 *   (they don't shift the focused pane).
 */

import { getActiveTab, type TabManager } from '../../tabs/tab-state-manager.svelte'
import type { TabState } from '../../tabs/tab-types'
import { resolvePathVolume, pathExists, type Location, type PathVolumeResolution } from '#lib/tauri-commands/index.js'
import { requestVolumeRefresh } from '#lib/stores/volume-store.svelte.js'
import { homeVolumeId } from '../../navigation/home-volume'
import { resolveValidPath } from '../../navigation/path-resolution'
import { getAppLogger } from '#lib/logging/logger.js'
import { addToast } from '#lib/ui/toast/index.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { displayPath } from '#lib/utils/display-path.js'
import type { VolumeUnmounted } from '#lib/ipc/bindings.js'
import type { VolumeInfo } from '../../types'
import type { NavigateIntent, NavigateResult, NavigateTo } from './navigate'
import type { ReturnPoint } from './return-point'
import type { CancelLoadingPayload, ListingLoad, VolumeChangePayload } from '../types'
import { lastName, parentOrRoot, pathRelativeTo } from '#lib/path/grammar.js'

const log = getAppLogger('fileExplorer')

export interface EdgeFlowHandlersDeps {
  navigate: (intent: NavigateIntent) => NavigateResult
  /** The pane's return point while one is in force (`navigate.ts::returnPointFor`). */
  getReturnPoint: (pane: 'left' | 'right') => ReturnPoint | null
  getPaneVolumeId: (pane: 'left' | 'right') => string
  getPanePath: (pane: 'left' | 'right') => string
  getTabMgr: (pane: 'left' | 'right') => TabManager
  getVolumes: () => VolumeInfo[]
  followFocusedPane: () => void
}

export interface EdgeFlowHandlers {
  handleCancelLoading: (pane: 'left' | 'right', cancelled: CancelLoadingPayload) => void
  handleMtpFatalError: (pane: 'left' | 'right', errorMessage: string) => Promise<void>
  handleRetryUnreachable: (pane: 'left' | 'right') => Promise<void>
  handleOpenHome: (pane: 'left' | 'right') => Promise<void>
  handleVolumeUnmount: (event: VolumeUnmounted) => Promise<void>
  /** The pane's folder is gone, its whole volume with it, so it goes to `change`'s place. */
  handleFellOffVolume: (pane: 'left' | 'right', change: VolumeChangePayload) => void
}

/** A pane the folder watcher moved off a volume before a mount watcher said the volume left. */
interface FellOff {
  from: Location
  /** Where it landed. Once it stands elsewhere, the person has moved on. */
  landing: { tabId: string; historyIndex: number }
}

/**
 * The entry the cursor lands on when a cancel returns to `shown`: the folder the load
 * was opening when it sits right inside, or, for a cancelled re-list of `shown`
 * itself, the entry that load was bringing under the cursor.
 */
function selectionOnReturn(shown: Location, cancelled: ListingLoad): string | undefined {
  if (shown.volumeId !== cancelled.volumeId) return undefined
  if (shown.path === cancelled.path) return cancelled.selectName
  return parentOrRoot(cancelled.path) === shown.path ? lastName(cancelled.path) : undefined
}

/** Read anew: the person can press "Open home folder" while a Retry is out. */
function isUnreachable(tab: TabState): boolean {
  return tab.unreachable !== null
}

export function createEdgeFlowHandlers(deps: EdgeFlowHandlersDeps): EdgeFlowHandlers {
  /**
   * Escape during a load puts the pane back on what it last showed
   * (`pane/DETAILS.md` § "Escape during a load"): undo the commits that ran ahead of
   * the listing, else re-list the last shown location, else walk up from the
   * cancelled folder, since nothing was shown yet.
   */
  function handleCancelLoading(pane: 'left' | 'right', { cancelled, lastShown }: CancelLoadingPayload): void {
    const point = deps.getReturnPoint(pane)
    if (point) {
      returnFromCancel(pane, { returnTo: point }, selectionOnReturn(point.shown, cancelled))
    } else if (cancelled.volumeId === deps.getPaneVolumeId(pane)) {
      if (lastShown?.volumeId !== cancelled.volumeId) {
        walkUpFrom(pane, cancelled)
        return
      }
      returnFromCancel(pane, { goTo: lastShown }, selectionOnReturn(lastShown, cancelled))
    }
    // Otherwise the load was one the pane had already left (for another volume,
    // say), and stopping it was the whole job.
    deps.followFocusedPane()
  }

  function returnFromCancel(pane: 'left' | 'right', to: NavigateTo, selectName: string | undefined): void {
    const result = deps.navigate({ pane, to, source: 'cancel', selectName })
    // Nobody awaits the return trip: a listing error there shows in the pane, and a
    // second Escape cancels it.
    if (result.status === 'started') void result.settled.catch(() => {})
  }

  function walkUpFrom(pane: 'left' | 'right', cancelled: ListingLoad): void {
    const parentPath = parentOrRoot(cancelled.path)
    // Asking the load's own volume: the boot disk says "gone" for a phone's or server's folders.
    // No `connectionState`, so a live session keeps the short 1 s step: the user just cancelled
    // because this volume was slow, and waiting out its stalls is what they declined.
    const volume = deps.getVolumes().find((v) => v.id === cancelled.volumeId)
    void resolveValidPath(parentPath, { volumeRoot: volume?.path, volumeId: volume?.id }).then((validPath) => {
      const target = validPath ?? '~'
      const isOutsideVolume = cancelled.volumeId !== 'root' && (target === '~' || target === '/')
      // Volume root unreachable ⇒ switch to the root volume; otherwise stay on the
      // pane's volume at the resolved parent. No history push: the walk-up corrects
      // the cancelled destination, it's no new Back target. The subscriber persists
      // the store mutation.
      deps.navigate({
        pane,
        to: {
          selectVolume: { volumeId: isOutsideVolume ? 'root' : deps.getPaneVolumeId(pane), path: target },
        },
        source: 'cancel',
        pushHistory: false,
      })
      deps.followFocusedPane()
    })
  }

  async function handleMtpFatalError(pane: 'left' | 'right', errorMessage: string): Promise<void> {
    log.warn('{pane} pane MTP fatal error, falling back to default volume: {error}', { pane, error: errorMessage })
    const defaultVolumeId = await homeVolumeId()
    const defaultVolume = deps.getVolumes().find((v) => v.id === defaultVolumeId)
    const defaultPath = defaultVolume?.path ?? '~'

    // Fallback to the default volume, pushing a history entry. The subscriber
    // persists the store mutation `navigate()`'s commit makes.
    deps.navigate({
      pane,
      to: { selectVolume: { volumeId: defaultVolumeId, path: defaultPath } },
      source: 'fallback',
    })
  }

  async function handleRetryUnreachable(pane: 'left' | 'right'): Promise<void> {
    const tab = getActiveTab(deps.getTabMgr(pane))
    if (!tab.unreachable) return

    const originalPath = tab.unreachable.originalPath
    tab.unreachable = { originalPath, retrying: true }

    // Try to resolve the volume via statfs (backend has its own 2s timeout).
    // The resolve-timeout fallback to the default volume survives.
    let result: PathVolumeResolution
    try {
      result = await resolvePathVolume(originalPath)
    } catch (error) {
      log.warn('Retrying an unreachable tab broke down: {error}', { error })
      // The banner stays, with its Retry: opening the path on a guessed volume could show another drive.
      // ❗ Unless "Open home folder" took the tab away meanwhile: that folder is fine.
      if (isUnreachable(tab)) tab.unreachable = { originalPath, retrying: false }
      return
    }

    const volumeId = result.volume ? result.volume.id : await homeVolumeId()

    // Clear unreachable BEFORE navigating, then commit + refresh (ordering
    // preserved). Let FilePane try to load the directory directly: even if
    // volume resolution timed out, the directory itself may be reachable.
    tab.unreachable = null
    deps.navigate({ pane, to: { selectVolume: { volumeId, path: originalPath } }, source: 'fallback' })

    // Sync the volume selector; retry may have fixed a mount that was stale.
    requestVolumeRefresh()

    log.info('Volume retry navigating to {path} on volume {volumeId}', {
      path: originalPath,
      volumeId,
    })
  }

  async function handleOpenHome(pane: 'left' | 'right'): Promise<void> {
    const tab = getActiveTab(deps.getTabMgr(pane))
    tab.unreachable = null

    const defaultId = await homeVolumeId()
    const homePath = '~'
    deps.navigate({ pane, to: { selectVolume: { volumeId: defaultId, path: homePath } }, source: 'fallback' })
    log.info('Unreachable tab opened home folder for {pane} pane', { pane })
  }

  /**
   * Whether `place` is on what left. A volume id means the volume itself is gone, so every pane on
   * it moves. A mount path alone means only that path is gone: the volume may still serve from another
   * root (a macOS double mount, a Windows share whose mapped letter went while its UNC spelling stays,
   * #1492), so only a pane standing under the path moves.
   */
  function isOn(place: Location, { volumeId, volumePath }: VolumeUnmounted): boolean {
    if (volumeId !== null) return place.volumeId === volumeId
    // Folded: the mount watcher's spelling of a root can differ in case from the pane's
    // (`w:/` and `W:/`), and two live mount points told apart by case alone don't occur.
    return volumePath !== '' && pathRelativeTo(place.path, volumePath, { caseSensitive: false }) !== null
  }

  /**
   * Says why the panes on a drive that went by itself are home now: once, however many showed it. An
   * eject stays quiet, and so does a drive whose going a running operation reports. The backend tells
   * those apart (`cause`, `crates/cmdr-drives/src/departures.rs`).
   */
  function sayItWentAway({ volumeId, volumePath, cause }: VolumeUnmounted): void {
    if (cause !== 'wentAway') return
    // By path when only one mount of the volume went, since the volume is still there by its name.
    const name = volumeId === null ? undefined : deps.getVolumes().find((v) => v.id === volumeId)?.name
    const volumeName = name ?? displayPath(volumePath).replace(/[\\/]$/, '')
    addToast(tString('fileExplorer.pane.driveDisconnectedToast', { volumeName }), {
      id: `drive-disconnected:${volumeId ?? volumePath}`,
    })
  }

  const placeOf = (pane: 'left' | 'right'): Location => ({
    volumeId: deps.getPaneVolumeId(pane),
    path: deps.getPanePath(pane),
  })

  function landingOf(pane: 'left' | 'right'): FellOff['landing'] {
    const tab = getActiveTab(deps.getTabMgr(pane))
    return { tabId: tab.id, historyIndex: tab.history.currentIndex }
  }

  const fellOff = new Map<'left' | 'right', FellOff>()

  function handleFellOffVolume(pane: 'left' | 'right', { volumeId, targetPath, exact }: VolumeChangePayload): void {
    const from = placeOf(pane)
    deps.navigate({ pane, to: { selectVolume: { volumeId, path: targetPath } }, source: 'user', exact })
    fellOff.set(pane, { from, landing: landingOf(pane) })
  }

  /** Whether `pane` was on what left until its folder went, and still stands where that put it. Asked once. */
  function justFellOff(pane: 'left' | 'right', event: VolumeUnmounted): boolean {
    const fall = fellOff.get(pane)
    if (!fall || !isOn(fall.from, event)) return false
    fellOff.delete(pane)
    const now = landingOf(pane)
    return now.tabId === fall.landing.tabId && now.historyIndex === fall.landing.historyIndex
  }

  async function handleVolumeUnmount(event: VolumeUnmounted): Promise<void> {
    const panes = ['left', 'right'] as const
    const affected = panes.filter((pane) => isOn(placeOf(pane), event))
    const alreadyHome = panes.filter((pane) => justFellOff(pane, event))
    if (affected.length === 0 && alreadyHome.length === 0) return
    // Before the awaits: the volume list drops the drive, and its name, a moment later.
    sayItWentAway(event)
    if (affected.length === 0) return
    const defaultVolumeId = await homeVolumeId()
    // Navigate to home directory, falling back to / if home doesn't exist
    const homePath = (await pathExists('~')) ? '~' : '/'

    // Redirect each affected pane (independently — left and right) to the
    // default volume at home. `pushHistory: false` is the history-push
    // asymmetry: an unmount must NOT grow a Back target (unlike the MTP-fatal /
    // retry / open-home fallbacks, which DO push). The subscriber persists each
    // store mutation `navigate()`'s commit makes.
    for (const pane of affected) {
      deps.navigate({
        pane,
        to: { selectVolume: { volumeId: defaultVolumeId, path: homePath } },
        source: 'fallback',
        pushHistory: false,
      })
    }
  }

  return {
    handleCancelLoading,
    handleMtpFatalError,
    handleRetryUnreachable,
    handleOpenHome,
    handleVolumeUnmount,
    handleFellOffVolume,
  }
}
