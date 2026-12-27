import { SvelteMap, SvelteSet } from 'svelte/reactivity'
import { getVolumeSpace, type SpaceInfo } from '#lib/tauri-commands/index.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { withTimeout } from '#lib/utils/timing.js'
import type { VolumeInfo } from '../types'

const log = getAppLogger('fileExplorer')

const volumeSpaceTimeoutMs = 3000
const autoRetryDelayMs = 5000
const shakeAnimationMs = 400

export interface VolumeSpaceManager {
  volumeSpaceMap: SvelteMap<string, SpaceInfo>
  spaceTimedOutSet: SvelteSet<string>
  spaceRetryingSet: SvelteSet<string>
  spaceRetryFailedSet: SvelteSet<string>
  spaceRetryAttemptedSet: SvelteSet<string>
  spaceAutoRetryingSet: SvelteSet<string>
  fetchVolumeSpaces: (vols: VolumeInfo[]) => Promise<void>
  retryVolumeSpace: (volume: VolumeInfo) => void
  clearAll: () => void
  destroy: () => void
}

/**
 * What has to move for the cached figures to be worth re-asking: the volume set, plus each
 * phone's readiness, since a phone turning ready keeps its id.
 */
export function spaceRefreshKey(vols: readonly VolumeInfo[]): string {
  return vols.map((v) => `${v.id}:${v.deviceReadiness?.kind ?? ''}`).join(',')
}

export function createVolumeSpaceManager(): VolumeSpaceManager {
  const volumeSpaceMap = new SvelteMap<string, SpaceInfo>()
  const spaceTimedOutSet = new SvelteSet<string>()
  const spaceRetryingSet = new SvelteSet<string>()
  const spaceRetryFailedSet = new SvelteSet<string>()
  const spaceRetryAttemptedSet = new SvelteSet<string>()
  const spaceAutoRetryingSet = new SvelteSet<string>()
  const autoRetryTimers: ReturnType<typeof setTimeout>[] = []

  function handleRetryFailure(volId: string) {
    spaceRetryingSet.delete(volId)
    spaceAutoRetryingSet.delete(volId)
    spaceRetryFailedSet.add(volId)
    // Clear the shake trigger after the animation completes (~300ms)
    setTimeout(() => {
      spaceRetryFailedSet.delete(volId)
    }, shakeAnimationMs)
  }

  /** The volume's space, or `null` when there's no answer: too slow, or asking broke down. */
  async function askForSpace(volume: VolumeInfo) {
    try {
      return await withTimeout(getVolumeSpace(volume.path), volumeSpaceTimeoutMs, null)
    } catch (error) {
      log.warn('Asking for the free space of {volumeId} broke down: {error}', { volumeId: volume.id, error })
      return null
    }
  }

  async function doRetryVolumeSpace(volume: VolumeInfo, isAutoRetry: boolean) {
    spaceRetryingSet.add(volume.id)
    spaceRetryFailedSet.delete(volume.id)
    spaceRetryAttemptedSet.add(volume.id)
    if (isAutoRetry) spaceAutoRetryingSet.add(volume.id)

    const result = await askForSpace(volume)
    if (!result) {
      handleRetryFailure(volume.id)
      return
    }
    const { data: space, timedOut } = result
    if (!timedOut && space) {
      spaceTimedOutSet.delete(volume.id)
      spaceRetryingSet.delete(volume.id)
      spaceAutoRetryingSet.delete(volume.id)
      volumeSpaceMap.set(volume.id, space)
    } else {
      handleRetryFailure(volume.id)
    }
  }

  function scheduleAutoRetry(volume: VolumeInfo) {
    const timer = setTimeout(() => {
      // Only auto-retry if still timed out and not already retrying
      if (spaceTimedOutSet.has(volume.id) && !spaceRetryingSet.has(volume.id)) {
        void doRetryVolumeSpace(volume, true)
      }
    }, autoRetryDelayMs)
    autoRetryTimers.push(timer)
  }

  async function fetchVolumeSpaces(vols: VolumeInfo[]): Promise<void> {
    // Disk images (.dmg) are transient and effectively full; their free space is meaningless,
    // so skip the query entirely. With no entry in volumeSpaceMap / spaceTimedOutSet, the
    // dropdown renders no space bar for them.
    const physicalVolumes = vols.filter(
      (v) =>
        !v.isDiskImage &&
        (v.category === 'main_volume' || v.category === 'attached_volume' || v.category === 'mobile_device') &&
        // A phone owing its Allow tap can't answer yet. `spaceRefreshKey` brings it back when it can.
        (!v.deviceReadiness || v.deviceReadiness.kind === 'ready'),
    )
    await Promise.all(
      physicalVolumes
        .filter((v) => !volumeSpaceMap.has(v.id))
        .map(async (v) => {
          const result = await askForSpace(v)
          if (!result) {
            spaceTimedOutSet.add(v.id)
            scheduleAutoRetry(v)
            return
          }
          const { data: space, timedOut } = result
          if (timedOut || !space) {
            spaceTimedOutSet.add(v.id)
            scheduleAutoRetry(v)
          } else {
            spaceTimedOutSet.delete(v.id)
            volumeSpaceMap.set(v.id, space)
          }
        }),
    )
  }

  function retryVolumeSpace(volume: VolumeInfo) {
    // Debounce: ignore clicks while a retry is in flight
    if (spaceRetryingSet.has(volume.id)) return
    void doRetryVolumeSpace(volume, false)
  }

  function clearAll() {
    volumeSpaceMap.clear()
    spaceTimedOutSet.clear()
    spaceRetryingSet.clear()
    spaceRetryFailedSet.clear()
    spaceRetryAttemptedSet.clear()
    spaceAutoRetryingSet.clear()
  }

  function destroy() {
    for (const timer of autoRetryTimers) clearTimeout(timer)
  }

  return {
    volumeSpaceMap,
    spaceTimedOutSet,
    spaceRetryingSet,
    spaceRetryFailedSet,
    spaceRetryAttemptedSet,
    spaceAutoRetryingSet,
    fetchVolumeSpaces,
    retryVolumeSpace,
    clearAll,
    destroy,
  }
}
