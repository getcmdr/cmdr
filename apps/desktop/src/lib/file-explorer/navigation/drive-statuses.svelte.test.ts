/**
 * Unit tests for a pane's drive statuses: one instance serves the location bar's button, every
 * switcher row, and the palette, so what a picked action DOES is pinned once here.
 *
 * What a state MEANS is pure and tested elsewhere (`drive-status.test.ts`); what this owns is the routing: which IPC a pick calls,
 * which answers earn a toast, and that `credentials_needed` goes to the connect flow rather
 * than to a message the user can't act on.
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import type { EnableIndexingOutcome } from '#lib/ipc/bindings.js'

/** What `enableDriveIndex` / `rescanDriveIndex` answer: the typed outcome, or a transport break. */
type IndexingAnswer = Promise<{ status: 'ok'; data: EnableIndexingOutcome } | { status: 'error'; error: string }>

const enableDriveIndex = vi.fn<(volumeId: string) => IndexingAnswer>()
const rescanDriveIndex = vi.fn<(volumeId: string) => IndexingAnswer>()
const disableDriveIndex = vi.fn<(volumeId: string) => Promise<void>>(() => Promise.resolve())
const forgetDriveIndex = vi.fn<(volumeId: string) => Promise<void>>(() => Promise.resolve())
const mediaIndexVolumeState = vi.fn((_volumeId: string) => Promise.resolve({ enabled: true, qualifyingCount: 3 }))
const addToast = vi.fn((_message: string, _options: { level: string }) => 'toast-id')
const connectDirectly = vi.fn((_args: { volumeId: string; shareName: string }) =>
  Promise.resolve({ kind: 'connected' }),
)

vi.mock('#lib/tauri-commands/index.js', () => ({
  enableDriveIndex: (volumeId: string) => enableDriveIndex(volumeId),
  rescanDriveIndex: (volumeId: string) => rescanDriveIndex(volumeId),
  disableDriveIndex: (volumeId: string) => disableDriveIndex(volumeId),
  forgetDriveIndex: (volumeId: string) => forgetDriveIndex(volumeId),
  mediaIndexVolumeState: (volumeId: string) => mediaIndexVolumeState(volumeId),
}))

vi.mock('#lib/tauri-commands/indexing.js', () => ({
  getVolumeIndexStatusById: (volumeId: string) =>
    Promise.resolve({
      status: 'ok',
      data: { volumeId, enabled: false, freshness: null, scanCompletedAt: null, coalescedSignalsSinceSweep: 0 },
    }),
  onIndexFreshnessChanged: () => Promise.resolve(() => {}),
  onIndexScanStarted: () => Promise.resolve(() => {}),
  onIndexScanComplete: () => Promise.resolve(() => {}),
  onIndexScanAborted: () => Promise.resolve(() => {}),
}))

vi.mock('#lib/ui/toast/index.js', () => ({
  addToast: (message: string, options: { level: string }) => addToast(message, options),
}))

vi.mock('../network/direct-connect', () => ({
  connectDirectly: (args: { volumeId: string; shareName: string }) => connectDirectly(args),
}))

import { createDriveStatuses } from './drive-statuses.svelte'
import type { VolumeInfo } from '../types'

const drive: VolumeInfo = {
  id: 'volumes-backup',
  name: 'Backup',
  path: '/Volumes/Backup',
  category: 'attached_volume',
  isEjectable: true,
}

function ok(outcome: EnableIndexingOutcome): IndexingAnswer {
  return Promise.resolve({ status: 'ok' as const, data: outcome })
}

describe('drive-statuses', () => {
  let dispose: (() => void) | undefined

  function create() {
    let statuses!: ReturnType<typeof createDriveStatuses>
    dispose = $effect.root(() => {
      statuses = createDriveStatuses({ getVolumes: () => [drive], getActiveVolume: () => undefined })
    })
    return statuses
  }

  beforeEach(() => {
    vi.clearAllMocks()
  })

  afterEach(() => {
    dispose?.()
    dispose = undefined
  })

  it('a started rescan says nothing: the button saying so is the feedback', async () => {
    rescanDriveIndex.mockReturnValueOnce(ok({ status: 'started' }))
    const statuses = create()
    statuses.runAction(drive.id, 'rescan')
    await vi.waitFor(() => {
      expect(rescanDriveIndex).toHaveBeenCalledWith(drive.id)
    })
    expect(addToast).not.toHaveBeenCalled()
  })

  it('turning a drive on confirms it in a toast that leaves after five seconds', async () => {
    enableDriveIndex.mockReturnValueOnce(ok({ status: 'started' }))
    const statuses = create()
    statuses.runAction(drive.id, 'enable')
    await vi.waitFor(() => {
      expect(addToast).toHaveBeenCalled()
    })
    expect(addToast.mock.calls[0][1]).toEqual(expect.objectContaining({ level: 'info', timeoutMs: 5000 }))
  })

  it('a deferred rescan promises it in a toast, so the button never looks dead', async () => {
    rescanDriveIndex.mockReturnValueOnce(ok({ status: 'deferred_until_search_ends' }))
    const statuses = create()
    statuses.runAction(drive.id, 'rescan')
    await vi.waitFor(() => {
      expect(addToast).toHaveBeenCalled()
    })
    expect(addToast.mock.calls[0][1]).toEqual(expect.objectContaining({ level: 'info' }))
  })

  // ❗ Not a toast: a missing credential is fixed by signing in, which the connect flow does.
  it('a credentials refusal goes to the connect flow, not to a message', async () => {
    enableDriveIndex.mockReturnValueOnce(ok({ status: 'refused', reason: 'credentials_needed' }))
    const statuses = create()
    statuses.runAction(drive.id, 'enable')
    await vi.waitFor(() => {
      expect(connectDirectly).toHaveBeenCalledWith({ volumeId: drive.id, shareName: 'Backup' })
    })
    expect(addToast).not.toHaveBeenCalled()
  })

  it('stop and disable both turn the drive off; forget deletes its index', async () => {
    const statuses = create()
    statuses.runAction(drive.id, 'stop')
    statuses.runAction(drive.id, 'disable')
    statuses.runAction(drive.id, 'forget')
    await vi.waitFor(() => {
      expect(forgetDriveIndex).toHaveBeenCalledWith(drive.id)
    })
    expect(disableDriveIndex).toHaveBeenCalledTimes(2)
  })

  // ⚠️ A Rust `Err(String)` arrives as a VALUE, not a throw, which is what the pure
  // `driveIndexActionFeedback` answers; a real transport break is what lands here.
  it('a broken call still says something', async () => {
    enableDriveIndex.mockReturnValueOnce(Promise.reject(new Error('nope')))
    const statuses = create()
    statuses.runAction(drive.id, 'enable')
    await vi.waitFor(() => {
      expect(addToast).toHaveBeenCalled()
    })
    expect(addToast.mock.calls[0][1]).toEqual(expect.objectContaining({ level: 'error' }))
  })

  it('fills both maps for the rows a just-opened switcher shows, and skips non-drives', async () => {
    const favorite: VolumeInfo = {
      id: 'fav-1',
      name: 'Documents',
      path: '/Users/test/Documents',
      category: 'favorite',
      isEjectable: false,
    }
    const statuses = create()
    statuses.fetchForRows([drive, favorite])
    await vi.waitFor(() => {
      expect(statuses.statusOf(drive)?.menu.map((fact) => fact.kind)).toEqual(['index', 'images'])
    })
    // A favorite is a shortcut into a drive, not a drive: no status, and no fetch for it.
    expect(statuses.statusOf(favorite)).toBeNull()
    expect(mediaIndexVolumeState).toHaveBeenCalledTimes(1)
  })
})
