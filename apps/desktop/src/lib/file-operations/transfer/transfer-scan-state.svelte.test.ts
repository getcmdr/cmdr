/**
 * Headless tests for `createTransferScanState`: a scan start that something else overtakes
 * before it's under way.
 *
 * The scan start is async: four listener registrations, then the `startScanPreview` IPC. Two
 * things can overtake it partway through, and neither may leave a listener or an orphan
 * preview behind:
 *
 * - **The dialog closes.** An MCP `dialog_confirm` takes it down at once, and both its parents
 *   null their props object on close. The factory's getters read the dialog's props, which are
 *   live getters into that object, so a read after unmount throws: the `null is not an object
 *   (evaluating 't.transferDialogProps.sourcePaths')` rejection E2E runs logged.
 *   `getSourcePaths` here throws the same way once the dialog is gone.
 * - **The Copy/Move toggle lands on a same-volume move.** The toggle effect cancels the preview
 *   and resets the scan state, so the start it overtook must not write its result back over
 *   that reset, or over the scan a toggle back to Copy starts in its place.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushSync } from 'svelte'
import * as commands from '#lib/tauri-commands/index.js'
import { createTransferScanState } from './transfer-scan-state.svelte'

vi.mock('#lib/tauri-commands/index.js', () => ({
  startScanPreview: vi.fn(),
  cancelScanPreview: vi.fn(() => Promise.resolve()),
  onScanPreviewProgress: vi.fn(),
  onScanPreviewComplete: vi.fn(),
  onScanPreviewError: vi.fn(),
  onScanPreviewCancelled: vi.fn(),
}))

vi.mock('#lib/settings/index.js', () => ({
  getSetting: vi.fn(() => 500),
}))

interface Deferred<T> {
  promise: Promise<T>
  resolve: (value: T) => void
}

function deferred<T>(): Deferred<T> {
  let resolve: (value: T) => void = () => {}
  const promise = new Promise<T>((settle) => {
    resolve = settle
  })
  return { promise, resolve }
}

/** Lets every pending continuation run, including ones nothing awaits anymore. */
async function settle(): Promise<void> {
  for (let i = 0; i < 5; i++) {
    await new Promise((done) => setTimeout(done, 0))
  }
}

describe('createTransferScanState', () => {
  let registrations: Deferred<undefined>
  let unlistens: Array<() => void>
  let destroyed: boolean
  const move = $state({ sameVolume: false })
  const filter = $state<{ onlyFiles: commands.NameFilter | null }>({ onlyFiles: null })
  let scan: ReturnType<typeof createTransferScanState>
  let destroyRoot: () => void

  beforeEach(() => {
    vi.clearAllMocks()
    registrations = deferred()
    unlistens = []
    destroyed = false
    move.sameVolume = false
    filter.onlyFiles = null
    vi.mocked(commands.startScanPreview).mockResolvedValue({ previewId: 'preview-1' })
    for (const register of [
      commands.onScanPreviewProgress,
      commands.onScanPreviewComplete,
      commands.onScanPreviewError,
      commands.onScanPreviewCancelled,
    ]) {
      vi.mocked(register).mockImplementation(async () => {
        await registrations.promise
        const unlisten = vi.fn()
        unlistens.push(unlisten)
        return unlisten
      })
    }
    destroyRoot = $effect.root(() => {
      scan = createTransferScanState({
        getSourcePaths: () => {
          // The dialog's prop getter, once its parent has nulled the props object.
          if (destroyed) throw new TypeError("null is not an object (evaluating 'transferDialogProps.sourcePaths')")
          return ['/src/a.txt']
        },
        getSourceVolumeId: () => 'root',
        getIsSameVolumeMove: () => move.sameVolume,
        getConfirmed: () => false,
        getDestroyed: () => destroyed,
        getScanPurpose: () => 'transfer',
        getOsJunkFiles: () => 'include',
        getOnlyFiles: () => filter.onlyFiles,
      })
    })
    // The toggle effect's first run is the one it skips; get it out of the way.
    flushSync()
  })

  afterEach(() => {
    destroyRoot()
  })

  /** What `TransferDialog`'s `onDestroy` does for a dialog that wasn't confirmed. */
  function close(): void {
    destroyed = true
    scan.freeAndCleanup()
  }

  /** Flips the Copy/Move toggle to or away from a same-volume move, and lets the effect react. */
  function setSameVolumeMove(sameVolume: boolean): void {
    move.sameVolume = sameVolume
    flushSync()
  }

  it('leaves a switch before the first start to that start, so one scan runs', async () => {
    registrations.resolve(undefined)
    setSameVolumeMove(true)
    setSameVolumeMove(false)
    await scan.scanStarted
    expect(commands.startScanPreview).not.toHaveBeenCalled()

    scan.start()
    await scan.scanStarted
    expect(commands.startScanPreview).toHaveBeenCalledOnce()
  })

  describe('closed before its scan preview is under way', () => {
    it('reads no props and keeps no listener when it closes while its listeners are still registering', async () => {
      scan.start()

      close()
      registrations.resolve(undefined)

      await expect(scan.scanStarted).resolves.toBeUndefined()
      expect(commands.startScanPreview).not.toHaveBeenCalled()
      expect(unlistens.length).toBeGreaterThan(0)
      for (const unlisten of unlistens) expect(unlisten).toHaveBeenCalledOnce()
    })

    it('frees its preview by its own id once the start lands after the dialog closed', async () => {
      const preview = deferred<{ previewId: string }>()
      vi.mocked(commands.startScanPreview).mockReturnValue(preview.promise)
      registrations.resolve(undefined)
      scan.start()
      await vi.waitFor(() => {
        expect(commands.startScanPreview).toHaveBeenCalledWith(
          expect.any(String),
          ['/src/a.txt'],
          'transfer',
          500,
          'root',
          'include',
          null,
        )
      })
      const minted = vi.mocked(commands.startScanPreview).mock.calls[0][0]
      expect(scan.previewId, 'the id is the dialog’s own, set before the start answers').toBe(minted)

      close()
      preview.resolve({ previewId: minted })

      await expect(scan.scanStarted).resolves.toBeUndefined()
      expect(commands.cancelScanPreview).toHaveBeenCalledWith(minted)
    })
  })

  describe('overtaken by the toggle to a same-volume move', () => {
    it('starts nothing and keeps no listener when the toggle lands while its listeners are still registering', async () => {
      scan.start()

      setSameVolumeMove(true)
      registrations.resolve(undefined)
      await settle()

      expect(commands.startScanPreview).not.toHaveBeenCalled()
      expect(unlistens.length).toBeGreaterThan(0)
      for (const unlisten of unlistens) expect(unlisten).toHaveBeenCalledOnce()
      expect(scan.isScanning).toBe(false)
      expect(scan.previewId).toBeNull()
    })

    it('frees its late preview and leaves the scan a toggle back to Copy started alone', async () => {
      const overtaken = deferred<{ previewId: string }>()
      vi.mocked(commands.startScanPreview)
        .mockReturnValueOnce(overtaken.promise)
        .mockImplementationOnce((previewId) => Promise.resolve({ previewId }))
      registrations.resolve(undefined)
      scan.start()
      await vi.waitFor(() => {
        expect(commands.startScanPreview).toHaveBeenCalledOnce()
      })
      const overtakenId = vi.mocked(commands.startScanPreview).mock.calls[0][0]

      setSameVolumeMove(true)
      // The toggle frees the overtaken preview by id at once, start still in flight.
      expect(commands.cancelScanPreview).toHaveBeenCalledWith(overtakenId)
      setSameVolumeMove(false)
      await vi.waitFor(() => {
        expect(commands.startScanPreview).toHaveBeenCalledTimes(2)
      })
      const currentId = vi.mocked(commands.startScanPreview).mock.calls[1][0]
      expect(currentId).not.toBe(overtakenId)
      await scan.scanStarted
      expect(scan.previewId).toBe(currentId)

      overtaken.resolve({ previewId: overtakenId })
      await settle()

      expect(commands.cancelScanPreview).not.toHaveBeenCalledWith(currentId)
      expect(scan.previewId).toBe(currentId)
    })
  })

  describe('"Only some files" (#707)', () => {
    const JPG = { include: ['*.jpg'], exclude: [] }
    const walked = () => vi.mocked(commands.startScanPreview).mock.calls.map((call) => call[6])

    function setFilter(onlyFiles: commands.NameFilter | null): void {
      filter.onlyFiles = onlyFiles
      flushSync()
    }

    it('walks again for other patterns, and not for the same ones', async () => {
      registrations.resolve(undefined)
      scan.start()
      await settle()
      setFilter(JPG)
      await settle()
      setFilter({ include: ['*.jpg'], exclude: [] })
      setFilter({ include: ['*.jpg'] })
      await settle()
      expect(walked()).toEqual([null, JPG])
      setFilter(null)
      await settle()
      expect(walked()).toEqual([null, JPG, null])
    })

    it('keeps the first walk when a confirm finds nothing new, and names the new preview when it does', async () => {
      registrations.resolve(undefined)
      scan.start()
      await scan.scanStarted
      const first = scan.previewId
      scan.followOnlyFiles()
      expect(scan.previewId).toBe(first)

      filter.onlyFiles = JPG
      scan.followOnlyFiles()
      await scan.scanStarted
      expect(scan.previewId).not.toBe(first)
      expect(scan.walkedOnlyFiles).toEqual(JPG)
      expect(commands.cancelScanPreview).toHaveBeenCalledWith(first)
    })

    it('starts nothing before the first scan, or for a same-volume move', async () => {
      registrations.resolve(undefined)
      setFilter(JPG)
      await settle()
      expect(commands.startScanPreview).not.toHaveBeenCalled()
      scan.start()
      setSameVolumeMove(true)
      setFilter(null)
      await settle()
      expect(walked()).not.toContain(null)
    })
  })

  // Umbrella #1946's rule: always a count and a rate, and the index total for a bar when it has one.
  describe('honest progress', () => {
    it('tracks the walk rate and the index total while counting, and drops the rate once done', async () => {
      type Listener = (event: Record<string, unknown>) => void
      const listeners: Record<string, Listener> = {}
      for (const [name, register] of [
        ['progress', commands.onScanPreviewProgress],
        ['complete', commands.onScanPreviewComplete],
      ] as const) {
        vi.mocked(register).mockImplementation((callback) => {
          listeners[name] = callback as unknown as Listener
          return Promise.resolve(vi.fn())
        })
      }
      const now = vi.spyOn(Date, 'now')
      scan.start()
      registrations.resolve(undefined)
      await settle()
      const previewId = scan.previewId
      const tick = (atMs: number, filesFound: number): void => {
        now.mockReturnValue(atMs)
        listeners.progress({
          previewId,
          filesFound,
          dirsFound: 0,
          bytesFound: 0,
          currentPath: null,
          expectedFilesTotal: 200_000,
        })
      }

      tick(1_000, 0)
      expect(scan.filesPerSecond, 'one sample is no rate').toBeNull()
      expect(scan.expectedFilesTotal).toBe(200_000)
      tick(2_000, 10_000)
      expect(scan.filesPerSecond).toBe(10_000)

      listeners.complete({ previewId, filesTotal: 200_000, dirsTotal: 0, bytesTotal: 0, dedupBytesTotal: 0 })
      expect(scan.filesPerSecond, 'a finished walk has no rate').toBeNull()
      now.mockRestore()
    })
  })
})
