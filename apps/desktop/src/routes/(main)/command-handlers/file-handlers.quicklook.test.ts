/**
 * The `file.quickLook` handler: opens or closes the panel, and keeps `quickLookState.isOpen`
 * honest with what the backend answers.
 *
 * A file inside an archive goes to the backend like any other: it copies the entry out to a
 * temp under the Quick Look size limit, and answers `tooLarge` above it, which the handler
 * says with a toast. Any answer but `shown` drops the optimistic `isOpen`, since no close
 * event follows a panel that never showed (a stale `true` would make the next Space "close"
 * a panel that isn't there).
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'

vi.mock('#lib/ui/toast/index.js', () => ({ addToast: vi.fn() }))
vi.mock('#lib/tauri-commands/index.js', () => ({
  showInFinder: vi.fn(),
  copyToClipboard: vi.fn(),
  quickLookOpen: vi.fn(() => Promise.resolve({ kind: 'shown' })),
  quickLookClose: vi.fn(() => Promise.resolve()),
  getInfo: vi.fn(),
  openInEditor: vi.fn(),
  cloudMakeAvailableOffline: vi.fn(),
  cloudRemoveDownload: vi.fn(),
  trackEvent: vi.fn(() => Promise.resolve()),
}))
vi.mock('#lib/file-explorer/pane/focused-pane-reads.js', () => ({
  getFocusedPanePath: vi.fn(() => '/x'),
  getFocusedPaneVolumeId: vi.fn(() => 'root'),
}))
vi.mock('#lib/file-explorer/quick-look/quick-look-too-large.js', () => ({ showQuickLookTooLarge: vi.fn() }))
// `file-handlers.ts` imports `capabilitiesFor`, which pulls in the volume store, so it's
// stubbed here to keep that import light; it needs no data for this test.
vi.mock('#lib/stores/volume-store.svelte.js', () => ({ getVolumes: () => [] }))

import { quickLookOpen, trackEvent } from '#lib/tauri-commands/index.js'
import { addToast } from '#lib/ui/toast/index.js'
import { getFocusedPanePath, getFocusedPaneVolumeId } from '#lib/file-explorer/pane/focused-pane-reads.js'
import { quickLookState } from '#lib/file-explorer/quick-look/quick-look-state.svelte.js'
import { showQuickLookTooLarge } from '#lib/file-explorer/quick-look/quick-look-too-large.js'
import { fileHandlers } from './file-handlers'
import type { CommandHandlerContext } from './types'

/** A handler context whose cursor sits on `path`. */
function ctxAt(path: string): CommandHandlerContext {
  return {
    explorerRef: { getFileAndPathUnderCursor: () => ({ path, filename: path.split('/').pop() ?? path }) },
    ctx: {},
    dispatchArgs: undefined,
  } as unknown as CommandHandlerContext
}

beforeEach(() => {
  vi.clearAllMocks()
  quickLookState.isOpen = false
})

describe('file.quickLook on a file inside an archive', () => {
  it('asks the backend to preview it, which copies the entry out', async () => {
    await fileHandlers['file.quickLook'](ctxAt('/x/foo.zip/inner.txt'))
    expect(quickLookOpen).toHaveBeenCalledWith('/x/foo.zip/inner.txt', 'root')
    expect(quickLookState.isOpen).toBe(true)
  })

  it('says the file is too big when the backend refuses it over the limit, and leaves isOpen false', async () => {
    vi.mocked(quickLookOpen).mockResolvedValueOnce({ kind: 'tooLarge', size: 120_000_000, limit: 50_000_000 })
    await fileHandlers['file.quickLook'](ctxAt('/x/foo.zip/huge.mov'))
    expect(showQuickLookTooLarge).toHaveBeenCalledWith(120_000_000, 50_000_000, '/x/foo.zip/huge.mov')
    expect(quickLookState.isOpen).toBe(false)
  })

  it('opens Quick Look on the archive file itself, a real file on disk', async () => {
    await fileHandlers['file.quickLook'](ctxAt('/x/foo.zip'))
    expect(quickLookOpen).toHaveBeenCalledWith('/x/foo.zip', 'root')
    expect(quickLookState.isOpen).toBe(true)
  })
})

describe('file.quickLook on a volume the panel cannot preview', () => {
  it('drops the optimistic isOpen when the backend skips the open', async () => {
    // An MTP phone's paths aren't real files to macOS, so the backend opens nothing and no
    // close event ever follows.
    vi.mocked(quickLookOpen).mockResolvedValueOnce({ kind: 'notPreviewable' })
    await fileHandlers['file.quickLook'](ctxAt('/x/normal.txt'))
    expect(quickLookState.isOpen).toBe(false)
    expect(showQuickLookTooLarge).not.toHaveBeenCalled()
  })

  it('keeps it when a cursor move took the slow open over, so the panel opens on the new row', async () => {
    // Follow mode answers for the panel now (`quick-look-follow.svelte.ts`); a close would
    // have dropped `isOpen` itself. Pre-fix this dropped it, and the panel never appeared.
    vi.mocked(quickLookOpen).mockResolvedValueOnce({ kind: 'superseded' })
    await fileHandlers['file.quickLook'](ctxAt('/x/photos.zip/a.jpg'))
    expect(quickLookState.isOpen).toBe(true)
  })
})

// A feature whose only metric is its last step can't tell "nobody uses it" from
// "everybody is refused", so every outcome is counted once.
describe('file.quickLook reports every outcome', () => {
  /** The `outcome` prop of the single `quick_look_used` event this dispatch produced. */
  function outcome(): unknown {
    const calls = vi.mocked(trackEvent).mock.calls.filter(([name]) => name === 'quick_look_used')
    expect(calls).toHaveLength(1)
    return calls[0][1]?.outcome
  }

  it('reports opened for a file the panel shows', async () => {
    await fileHandlers['file.quickLook'](ctxAt('/x/normal.txt'))
    expect(outcome()).toBe('opened')
  })

  it('reports tooLarge for an archive entry over the limit', async () => {
    vi.mocked(quickLookOpen).mockResolvedValueOnce({ kind: 'tooLarge', size: 2, limit: 1 })
    await fileHandlers['file.quickLook'](ctxAt('/x/foo.zip/big.bin'))
    expect(outcome()).toBe('tooLarge')
  })

  it('reports notPreviewable when nothing could show', async () => {
    vi.mocked(quickLookOpen).mockResolvedValueOnce({ kind: 'notPreviewable' })
    await fileHandlers['file.quickLook'](ctxAt('/x/normal.txt'))
    expect(outcome()).toBe('notPreviewable')
  })

  it('reports closed when the toggle closes an open panel', async () => {
    quickLookState.isOpen = true
    await fileHandlers['file.quickLook'](ctxAt('/x/normal.txt'))
    expect(outcome()).toBe('closed')
  })

  it('reports noTarget when the cursor sits on nothing', async () => {
    await fileHandlers['file.quickLook']({
      explorerRef: { getFileAndPathUnderCursor: () => undefined },
      ctx: {},
      dispatchArgs: undefined,
    } as unknown as CommandHandlerContext)
    expect(outcome()).toBe('noTarget')
  })
})

describe('file.quickLook on the Servers list', () => {
  /** A Servers row is a server: its `smb://` or place path must never reach macOS as a file. */
  it('says a server is no file to preview, and opens nothing', async () => {
    vi.mocked(getFocusedPaneVolumeId).mockReturnValue('network')
    vi.mocked(getFocusedPanePath).mockReturnValue('smb://')
    await fileHandlers['file.quickLook'](ctxAt('smb://testnas'))
    vi.mocked(getFocusedPaneVolumeId).mockReturnValue('root')
    vi.mocked(getFocusedPanePath).mockReturnValue('/x')
    expect(quickLookOpen).not.toHaveBeenCalled()
    expect(quickLookState.isOpen).toBe(false)
    expect(addToast).toHaveBeenCalledWith(
      expect.stringContaining('testnas'),
      expect.objectContaining({
        level: 'info',
        id: 'servers-not-a-file',
        timeoutMs: 15_000,
      }),
    )
  })
})
