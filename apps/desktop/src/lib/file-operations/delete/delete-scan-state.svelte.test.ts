/**
 * Headless tests for `createDeleteScanState`: when the online-only answer a confirm waits on
 * settles, and what the tallies and preview id do along the way. The dialog-level suites
 * (`DeleteDialog.cloud-storage`, `.early-close`) cover the same paths through the UI; these pin
 * the factory's own contract without mounting anything.
 */

import { beforeEach, describe, expect, it, vi, afterEach } from 'vitest'
import * as commands from '#lib/tauri-commands/index.js'
import type {
  ScanPreviewCancelledEvent,
  ScanPreviewCompleteEvent,
  ScanPreviewErrorEvent,
  ScanPreviewProgressEvent,
} from '#lib/ipc/bindings.js'
import { holdOperationStartReply } from '../transfer/transfer-dispatch'
import { createDeleteScanState } from './delete-scan-state.svelte'
import { pinMintedIds, unpinMintedIds } from '../test-minted-ids'

// The dialog mints its own preview id; the scan events these tests emit name it.
beforeEach(() => {
  pinMintedIds('preview-1')
})
afterEach(() => {
  unpinMintedIds()
})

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

vi.mock('../transfer/transfer-dispatch', () => ({
  holdOperationStartReply: vi.fn(),
}))

type Handler<E> = (event: E) => void

/** Lets every pending continuation run. */
async function settle(): Promise<void> {
  for (let i = 0; i < 5; i++) {
    await new Promise((done) => setTimeout(done, 0))
  }
}

/** Resolves to `true` if `promise` settled within the current macrotask flush. */
async function hasSettled(promise: Promise<unknown>): Promise<boolean> {
  let settled = false
  void promise.then(() => {
    settled = true
  })
  await settle()
  return settled
}

function progress(previewId: string, onlineOnlyFound: boolean): ScanPreviewProgressEvent {
  return {
    previewId,
    filesFound: 3,
    dirsFound: 1,
    bytesFound: 300,
    currentDir: '/cloud/folder',
    onlineOnlyFound,
  } as ScanPreviewProgressEvent
}

function complete(previewId: string, onlineOnlyFound: boolean): ScanPreviewCompleteEvent {
  return { previewId, filesTotal: 5, dirsTotal: 2, bytesTotal: 500, onlineOnlyFound } as ScanPreviewCompleteEvent
}

describe('createDeleteScanState', () => {
  let onProgress: Handler<ScanPreviewProgressEvent>
  let onComplete: Handler<ScanPreviewCompleteEvent>
  let onError: Handler<ScanPreviewErrorEvent>
  let onCancelled: Handler<ScanPreviewCancelledEvent>
  let destroyed: boolean

  beforeEach(() => {
    vi.clearAllMocks()
    destroyed = false
    vi.mocked(commands.startScanPreview).mockResolvedValue({ previewId: 'preview-1' })
    vi.mocked(commands.onScanPreviewProgress).mockImplementation((handler) => {
      onProgress = handler
      return Promise.resolve(vi.fn())
    })
    vi.mocked(commands.onScanPreviewComplete).mockImplementation((handler) => {
      onComplete = handler
      return Promise.resolve(vi.fn())
    })
    vi.mocked(commands.onScanPreviewError).mockImplementation((handler) => {
      onError = handler
      return Promise.resolve(vi.fn())
    })
    vi.mocked(commands.onScanPreviewCancelled).mockImplementation((handler) => {
      onCancelled = handler
      return Promise.resolve(vi.fn())
    })
  })

  function create() {
    return createDeleteScanState({
      getSourcePaths: () => ['/cloud/folder'],
      getSourceVolumeId: () => 'root',
      getDestroyed: () => destroyed,
      getMayHoldHiddenLinks: () => false,
    })
  }

  it('answers on the first progress tick that finds online-only content, without waiting for the walk to finish', async () => {
    const scan = create()
    scan.start()
    await scan.scanStarted
    const answer = scan.awaitOnlineOnlyAnswer(undefined)
    expect(await hasSettled(answer)).toBe(false)

    onProgress(progress('preview-1', true))

    expect(await hasSettled(answer)).toBe(true)
    expect(scan.onlineOnlyFoundByWalk).toBe('mixed')
    expect(scan.isScanning).toBe(true)
    expect(scan.filesFound).toBe(3)
    expect(scan.currentDir).toBe('/cloud/folder')
  })

  it('carries the index file total, the denominator for the counting bar', async () => {
    const scan = create()
    scan.start()
    await scan.scanStarted
    expect(scan.expectedFilesTotal).toBeNull()
    onProgress({ ...progress('preview-1', false), expectedFilesTotal: 40 })
    expect(scan.expectedFilesTotal).toBe(40)
  })

  it('keeps waiting through ticks that find nothing, and answers on the completion', async () => {
    const scan = create()
    scan.start()
    await scan.scanStarted
    const answer = scan.awaitOnlineOnlyAnswer(undefined)

    onProgress(progress('preview-1', false))
    expect(await hasSettled(answer)).toBe(false)

    onComplete(complete('preview-1', false))
    expect(await hasSettled(answer)).toBe(true)
    expect(scan.onlineOnlyFoundByWalk).toBeNull()
    expect(scan.scanComplete).toBe(true)
    expect(scan.bytesFound).toBe(500)
  })

  it('answers when no volume serves the source, so a confirm falls back to the trash', async () => {
    vi.mocked(commands.startScanPreview).mockResolvedValue({ refusal: { kind: 'volumeNotFound' } } as never)
    const scan = create()
    scan.start()
    await scan.scanStarted

    expect(await hasSettled(scan.awaitOnlineOnlyAnswer(undefined))).toBe(true)
    expect(scan.isScanning).toBe(false)
    expect(scan.previewId).toBeNull()
  })

  it('tells a waiting agent to hold for as long as the answer may take', async () => {
    const scan = create()
    scan.start()
    await scan.scanStarted

    void scan.awaitOnlineOnlyAnswer('mcp-7')
    expect(holdOperationStartReply).toHaveBeenCalledWith('mcp-7', 90_000)

    vi.mocked(holdOperationStartReply).mockClear()
    void scan.awaitOnlineOnlyAnswer(undefined)
    expect(holdOperationStartReply).not.toHaveBeenCalled()
  })

  it('ignores events from another preview once its own id is known', async () => {
    const scan = create()
    scan.start()
    await scan.scanStarted

    onProgress(progress('preview-stale', true))

    expect(scan.onlineOnlyFoundByWalk).toBeNull()
    expect(scan.filesFound).toBe(0)
  })

  it('frees only a preview it has an id for', async () => {
    const scan = create()
    scan.freePreview()
    expect(commands.cancelScanPreview).not.toHaveBeenCalled()

    scan.start()
    await scan.scanStarted
    scan.freePreview()
    expect(commands.cancelScanPreview).toHaveBeenCalledWith('preview-1')
  })

  it('releases a waiting confirm on teardown', async () => {
    const scan = create()
    scan.start()
    await scan.scanStarted
    const answer = scan.awaitOnlineOnlyAnswer(undefined)

    scan.settleOnlineOnlyAnswer()

    expect(await hasSettled(answer)).toBe(true)
  })

  /**
   * #1358: a walk that stopped (an error, the watchdog's timeout, or a refusal before it began)
   * left "0 bytes / 0 files" with nothing saying so, which reads as "nothing to delete".
   */
  describe('a walk that stopped says so', () => {
    it('answers `nothingCounted` for a refusal before anything walked', async () => {
      vi.mocked(commands.startScanPreview).mockResolvedValue({
        refusal: { type: 'source_not_connected', volumeId: 'vol-x' },
      } as never)
      const scan = create()
      scan.start()
      await scan.scanStarted

      expect(scan.countStopped).toBe('nothingCounted')
    })

    it('answers `nothingCounted` for an error before any tick, and `partlyCounted` after one', async () => {
      const early = create()
      early.start()
      await early.scanStarted
      onError({ previewId: 'preview-1', message: 'x', timedOut: false })
      expect(early.countStopped).toBe('nothingCounted')

      const late = create()
      late.start()
      await late.scanStarted
      onProgress(progress('preview-1', false))
      onError({ previewId: 'preview-1', message: 'x', timedOut: true })
      expect(late.countStopped).toBe('partlyCounted')
      expect(late.filesFound).toBe(3)
    })

    it('stays `null` for a walk that finished, was cancelled, or met the home folder', async () => {
      const done = create()
      done.start()
      await done.scanStarted
      onComplete(complete('preview-1', false))
      expect(done.countStopped).toBeNull()

      const cancelled = create()
      cancelled.start()
      await cancelled.scanStarted
      onCancelled({ previewId: 'preview-1' })
      expect(cancelled.countStopped).toBeNull()

      vi.mocked(commands.startScanPreview).mockResolvedValue({
        refusal: { type: 'home_folder', path: '/Users/test_user_1', relation: 'is' },
      } as never)
      const home = create()
      home.start()
      await home.scanStarted
      expect(home.countStopped).toBeNull()
    })
  })
})
