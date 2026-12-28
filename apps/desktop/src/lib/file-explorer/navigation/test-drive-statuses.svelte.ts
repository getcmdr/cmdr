/**
 * Drive statuses for a test that mounts something they're passed into: stubs that say nothing, or
 * the real source over the test's own mocks.
 */

import { getVolumes } from '#lib/stores/volume-store.svelte.js'
import { createDriveStatuses, type DriveStatuses } from './drive-statuses.svelte'
import type { VolumeInfo } from '../types'

/** Statuses of drives with nothing to say. `patch` answers what the test is about. */
export function stubStatuses(patch: Partial<DriveStatuses> = {}): DriveStatuses {
  return {
    statusOf: () => null,
    statusFor: () => undefined,
    imageStateFor: () => undefined,
    directSwitches: { valueFor: () => undefined, fetchForRows: () => Promise.resolve(), pick: () => Promise.resolve() },
    fetchForRows: () => {},
    runEntry: () => Promise.resolve(),
    runAction: () => {},
    destroy: () => {},
    ...patch,
  }
}

/** The real source, living until `dispose`. */
export function realStatuses(getActiveVolume: () => VolumeInfo | undefined = () => undefined): {
  statuses: DriveStatuses
  dispose: () => void
} {
  let statuses!: DriveStatuses
  const dispose = $effect.root(() => {
    statuses = createDriveStatuses({ getVolumes, getActiveVolume })
  })
  return {
    statuses,
    dispose: () => {
      statuses.destroy()
      dispose()
    },
  }
}
