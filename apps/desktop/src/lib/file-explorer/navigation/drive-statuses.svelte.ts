/**
 * Every drive's status, for the surfaces of one pane: the button in the location bar (the ACTIVE
 * drive), the switcher's rows, and the palette. One instance serves them all, so the event
 * subscriptions, the fetches, and the actions happen once.
 *
 * It collects the facts (the filesystem freshness off `drive-index-manager.svelte.ts`, the per-drive
 * IMAGE-index states, the reconnect manager's cycles, each share's direct-connection switch) and
 * runs what a pick does. What the facts MEAN is pure and lives in `drive-status.ts`.
 */

import { untrack } from 'svelte'
import { SvelteMap } from 'svelte/reactivity'
import {
  disableDriveIndex,
  enableDriveIndex,
  forgetDriveIndex,
  mediaIndexVolumeState,
  rescanDriveIndex,
  type MediaIndexVolumeState,
} from '#lib/tauri-commands/index.js'
import type { DriveIndexRefusal, VolumeIndexStatus } from '#lib/ipc/bindings.js'
import {
  getVolumeActivity,
  getVolumeAggregation,
  getVolumePhase,
  getVolumeScanRunKind,
  isVolumeCoveredInPhases,
} from '#lib/indexing/index-state.svelte.js'
import { isNetworkIndexRun } from '#lib/indexing/index-run-kind.js'
import {
  deriveRunLabel,
  deriveSteps,
  type AggregationSubPhase,
  type IndexRunKind,
} from '#lib/indexing/indexing-steps.js'
import { getEnrichingVolumes, getVolumeEnrichActivity } from '#lib/indexing/media-enrich-state.svelte.js'
import {
  getDirectSmbConnection,
  getDriveIndexingEnabled,
  getMediaIndexEnabled,
} from '#lib/settings/reactive-settings.svelte.js'
import { addToast } from '#lib/ui/toast/index.js'
import { nextStepToast, retireNextStepToast } from '#lib/ui/toast/next-step-toast.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { smbReconnectManager } from '../network/smb-reconnect-manager.svelte'
import { createDirectConnectionSwitches, type DirectConnectionSwitches } from './direct-connection-switch.svelte'
import { createDriveIndexManager, isDriveRow } from './drive-index-manager.svelte'
import { driveIndexActionFeedback, driveIndexRefusalMessageKey, type DriveIndexMenuAction } from './drive-index-status'
import { driveStatus, type ConnectionFacts, type DriveStatus, type ImageFacts, type IndexFacts } from './drive-status'
import { answersNow } from './connection-state'
import { connectDirectlyToRow } from './connect-directly-row'
import type { PaneOnVolume } from './connection-fixes'
import { runRowFix, runVolumeRowAction, type RowMenuPick } from './row-menu'
import type { VolumeInfo } from '../types'

export interface DriveStatusesDeps {
  /** The full store volume list, for naming a drive in a toast and in the connect flow. */
  getVolumes: () => VolumeInfo[]
  /** The volume the pane is on: its facts are fetched again whenever it changes. */
  getActiveVolume: () => VolumeInfo | undefined
}

export interface DriveStatuses {
  /**
   * The drive's status, or `null` for a place with nothing to say. Reactive. `withProgress` counts a
   * scan's live steps in, which changes twice a second: only an open menu asks for it.
   */
  statusOf: (volume: VolumeInfo, options?: { withProgress?: boolean }) => DriveStatus | null
  statusFor: (volumeId: string) => VolumeIndexStatus | undefined
  imageStateFor: (volumeId: string) => MediaIndexVolumeState | undefined
  /** Each SMB share's "Use Cmdr's fast direct connection" switch. */
  directSwitches: DirectConnectionSwitches
  /** Fetch every fact for the rows a just-opened switcher shows. */
  fetchForRows: (volumes: VolumeInfo[]) => void
  /**
   * Runs what a row's menu or the status menu offers about the drive: a fix, an index action, or the
   * row's detach. `pane` is the one standing on the volume, for a fix that has to put it somewhere.
   */
  runEntry: (pick: RowMenuPick, pane?: PaneOnVolume) => Promise<void>
  /** Runs an index action. Sync, because a menu's pick returns void. */
  runAction: (volumeId: string, action: DriveIndexMenuAction) => void
  destroy: () => void
}

/** How often an index's age is worth reading again: it's told in days. */
const AGE_CHECK_MS = 60 * 60 * 1000

export function createDriveStatuses(deps: DriveStatusesDeps): DriveStatuses {
  const driveIndex = createDriveIndexManager()
  const directSwitches = createDirectConnectionSwitches()

  // Fetched lazily (active drive always, switcher rows on open) and refreshed on that
  // volume's enrich events — bounded to the handful of shown drives, so no poll.
  const imageIndexStateMap = new SvelteMap<string, MediaIndexVolumeState>()

  async function fetchImageIndexState(volumeId: string): Promise<void> {
    try {
      imageIndexStateMap.set(volumeId, await mediaIndexVolumeState(volumeId))
    } catch {
      // Media index not ready / unavailable: no line for it until a later fetch.
    }
  }

  // Keep the active drive's facts fresh: refetch whenever it, or how it's reached, changes. Later
  // updates arrive through the manager's event subscriptions and the enrichment feed below
  // (subscribe, don't poll).
  $effect(() => {
    const active = deps.getActiveVolume()
    if (!active) return
    if (active.connectionState === 'os_mount') void directSwitches.fetchForRows([active])
    if (!isDriveRow(active)) return
    void driveIndex.fetchStatus(active.id)
    void fetchImageIndexState(active.id)
  })

  // Keep the tracked drives' image-index counts live: refetch whenever ANY volume's
  // enrichment activity changes (a pass starting, ticking, or ending). Reads the GLOBAL
  // `media-enrich-state` reactivity (app-wide, one publisher), so no `media-enrich-*`
  // listeners of our own. The map read is untracked so re-setting it here doesn't
  // re-trigger this effect.
  $effect(() => {
    getEnrichingVolumes() // reactive dep: re-runs on any enrichment-activity change
    for (const volumeId of untrack(() => [...imageIndexStateMap.keys()])) {
      void fetchImageIndexState(volumeId)
    }
  })

  // An index gets older while nothing else happens.
  let nowSecs = $state(Date.now() / 1000)
  $effect(() => {
    const clock = setInterval(() => {
      nowSecs = Date.now() / 1000
    }, AGE_CHECK_MS)
    return () => {
      clearInterval(clock)
    }
  })

  function connectionFacts(volume: VolumeInfo): ConnectionFacts | null {
    const state = volume.connectionState
    if (state === undefined || state === null) return null
    return {
      state,
      hasOsMountFallback: volume.capabilities?.hasOsMountFallback ?? false,
      cycle: smbReconnectManager.getState(volume.id)?.status ?? null,
      wantsDirect: getDirectSmbConnection() && directSwitches.valueFor(volume.id) !== false,
      canSignIn: smbReconnectManager.getSignInShape(volume.id)?.kind !== 'nothing',
    }
  }

  function indexFacts(volume: VolumeInfo, withProgress: boolean): IndexFacts | null {
    const status = driveIndex.statusMap.get(volume.id)
    if (!isDriveRow(volume) || status === undefined) return null
    const scanning = status.freshness === 'scanning'
    const facts = { status, masterEnabled: getDriveIndexingEnabled(), answers: answersNow(volume) }
    if (!scanning) return { ...facts, run: null, steps: [], found: 0 }
    const phase = getVolumePhase(volume.id)
    const scanRunKind = getVolumeScanRunKind(volume.id)
    const runKind: IndexRunKind =
      phase === 'replaying'
        ? 'replay'
        : isVolumeCoveredInPhases(volume.id)
          ? 'phased'
          : isNetworkIndexRun(volume.id, deps.getVolumes())
            ? 'network'
            : 'local'
    const run = deriveRunLabel(runKind, scanRunKind)
    if (!withProgress) return { ...facts, run, steps: [], found: 0 }
    const aggregationSubPhase = getVolumeAggregation(volume.id)?.phase as AggregationSubPhase | undefined
    return {
      ...facts,
      run,
      steps: deriveSteps({ runKind, phase, aggregationSubPhase, scanRunKind }),
      found: getVolumeActivity(volume.id)?.entriesScanned ?? 0,
    }
  }

  function imageFacts(volume: VolumeInfo): ImageFacts | null {
    const volumeState = imageIndexStateMap.get(volume.id)
    if (!isDriveRow(volume) || volumeState === undefined) return null
    return { enabled: getMediaIndexEnabled(), volumeState, enrichActivity: getVolumeEnrichActivity(volume.id) }
  }

  const indexToastId = (volumeId: string) => `drive-index:${volumeId}`

  /** Surface a typed index refusal: route credentials to login, else a friendly toast.
   *  The variant→copy mapping is the pure `driveIndexRefusalMessageKey` (unit-tested). */
  function handleRefusal(volumeId: string, name: string, reason: DriveIndexRefusal): void {
    const messageKey = driveIndexRefusalMessageKey(reason)
    if (messageKey === null) {
      // `credentials_needed`: reuse the direct-connect flow, which prompts for the
      // password and reconnects; the user can then turn indexing on again.
      void connectDirectlyToRow(volumeId, deps.getVolumes())
      return
    }
    addToast(tString(messageKey, { name }), {
      level: 'error',
      ...(messageKey === 'fileExplorer.navigation.driveIndex.driveLeaving'
        ? { id: indexToastId(volumeId) }
        : nextStepToast(indexToastId(volumeId))),
    })
  }

  // `enable`/`rescan` can be refused on SMB (a typed `DriveIndexRefusal`); we classify by
  // variant (never by message) and route `credentials_needed` into the direct-connect flow.
  async function runActionAsync(volumeId: string, action: DriveIndexMenuAction): Promise<void> {
    const name = deps.getVolumes().find((volume) => volume.id === volumeId)?.name ?? volumeId
    try {
      if (action === 'forget') {
        // Delete the drive's index DB entirely (vs disable, which keeps it on disk to
        // resume). The recovery path for an index stuck in a bad state. Its status goes
        // to "Indexing is off"; re-enabling does a fresh full scan.
        await forgetDriveIndex(volumeId)
      } else if (action === 'disable' || action === 'stop') {
        await disableDriveIndex(volumeId)
      } else {
        // enable | rescan: both return an EnableIndexingOutcome, and what it's worth
        // telling the user is the pure, unit-tested `driveIndexActionFeedback` — this
        // only carries the answer out.
        const outcome = action === 'enable' ? await enableDriveIndex(volumeId) : await rescanDriveIndex(volumeId)
        const feedback = driveIndexActionFeedback(action, outcome)
        if (feedback.kind === 'silent') retireNextStepToast(indexToastId(volumeId))
        if (feedback.kind === 'refusal') {
          handleRefusal(volumeId, name, feedback.reason)
        } else if (feedback.kind === 'toast') {
          addToast(tString(feedback.key, { name }), {
            level: feedback.level,
            ...(feedback.key === 'fileExplorer.navigation.driveIndex.refusedGeneric'
              ? nextStepToast(indexToastId(volumeId))
              : { id: indexToastId(volumeId), timeoutMs: feedback.timeoutMs }),
          })
        }
      }
    } catch {
      addToast(tString('fileExplorer.navigation.driveIndex.refusedGeneric', { name }), {
        level: 'error',
        ...nextStepToast(indexToastId(volumeId)),
      })
    }
    await driveIndex.fetchStatus(volumeId)
  }

  return {
    statusOf: (volume, { withProgress = false } = {}) =>
      driveStatus({
        name: volume.name,
        connection: connectionFacts(volume),
        index: indexFacts(volume, withProgress),
        images: imageFacts(volume),
        usbSpeed: volume.usbSpeed ?? null,
        nowSecs,
      }),
    statusFor: (volumeId) => driveIndex.statusMap.get(volumeId),
    imageStateFor: (volumeId) => imageIndexStateMap.get(volumeId),
    directSwitches,
    fetchForRows(volumes) {
      nowSecs = Date.now() / 1000
      void driveIndex.fetchStatuses(volumes)
      void directSwitches.fetchForRows(volumes)
      for (const volume of volumes) {
        if (isDriveRow(volume) && !imageIndexStateMap.has(volume.id)) void fetchImageIndexState(volume.id)
      }
    },
    async runEntry({ volume, entry }, pane) {
      if (entry.type === 'index') await runActionAsync(volume.id, entry.index)
      else if (entry.type === 'fix') await runRowFix({ volume, fix: entry.fix, pane })
      else if (entry.type === 'action') await runVolumeRowAction({ volume, action: entry.action })
    },
    runAction(volumeId, action) {
      void runActionAsync(volumeId, action)
    },
    destroy: driveIndex.destroy,
  }
}
