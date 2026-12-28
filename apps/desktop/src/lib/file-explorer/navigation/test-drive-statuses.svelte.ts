/**
 * Drive statuses for a test that mounts something they're passed into: stubs that say nothing, or
 * the real source over the test's own mocks.
 */

import { getVolumes } from '#lib/stores/volume-store.svelte.js'
import { createDriveStatuses, type DriveStatuses } from './drive-statuses.svelte'
import { driveStatus, type DriveStatus, type DriveStatusFacts, type IndexFacts } from './drive-status'
import type { VolumeIndexStatus } from '#lib/ipc/bindings.js'
import type { VolumeInfo } from '../types'

/** Statuses of drives with nothing to say. `patch` answers what the test is about. */
export function stubStatuses(patch: Partial<DriveStatuses> = {}): DriveStatuses {
  return {
    statusOf: () => null,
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

/** The clock these helpers' drives live by. */
export const TEST_NOW_SECS = 1_800_000_000
const DAY_SECS = 86_400

/** An index's facts: finished a day ago and fine, but for what the test says. */
export function testIndexFacts(status: Partial<VolumeIndexStatus>, patch: Partial<IndexFacts> = {}): IndexFacts {
  return {
    status: {
      volumeId: 'volumes-backup',
      enabled: true,
      freshness: 'fresh',
      failure: null,
      scanCompletedAt: TEST_NOW_SECS - DAY_SECS,
      scanDurationMs: 192_000,
      coalescedSignalsSinceSweep: 0,
      unreadableLocations: 0,
      unreadableRetried: false,
      unreadableSettled: true,
      nextSweepDueAt: null,
      liveWatch: true,
      holdsIndexStorage: false,
      ...status,
    },
    masterEnabled: true,
    answers: true,
    run: null,
    steps: [],
    found: 0,
    ...patch,
  }
}

/** An outdated index, last scanned this many days ago. */
export const outdatedIndex = (days: number): IndexFacts =>
  testIndexFacts({ freshness: 'stale', scanCompletedAt: TEST_NOW_SECS - days * DAY_SECS })

/** What the real rules say about these facts. */
export function testDriveStatus(name: string, facts: Partial<DriveStatusFacts>): DriveStatus | null {
  return driveStatus({
    name,
    connection: null,
    index: null,
    images: null,
    usbSpeed: null,
    nowSecs: TEST_NOW_SECS,
    ...facts,
  })
}
