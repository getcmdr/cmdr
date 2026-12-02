/**
 * Quick Look cursor-follow: while the panel is open, the path under the cursor goes to the
 * backend after the cursor rests. A file inside an archive or on a phone is previewed too
 * (the backend copies it out), so it waits longer, cursoring through a zip asks for the last
 * entry only, and a file over the size limit raises the one too-big toast.
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { flushSync } from 'svelte'

const { quickLookSetPath, showQuickLookTooLarge } = vi.hoisted(() => ({
  quickLookSetPath: vi.fn(),
  showQuickLookTooLarge: vi.fn(),
}))
vi.mock('#lib/tauri-commands/index.js', () => ({ quickLookSetPath, quickLookClose: vi.fn() }))
vi.mock('#lib/file-explorer/quick-look/quick-look-too-large.js', () => ({ showQuickLookTooLarge }))
vi.mock('#lib/logging/logger.js', () => ({
  getAppLogger: () => ({ debug: vi.fn(), info: vi.fn(), warn: vi.fn(), error: vi.fn() }),
}))
// The pace reads the volume's kind: an empty list classifies by the id alone.
vi.mock('#lib/stores/volume-store.svelte.js', () => ({ getVolumes: () => [] }))
vi.mock('#lib/settings/reactive-settings.svelte.js', () => ({ getShowVirtualGitPortal: () => true }))

import { quickLookState } from '#lib/file-explorer/quick-look/quick-look-state.svelte.js'
import { initQuickLookFollow } from './quick-look-follow.svelte'
import type { FilePaneAPI } from '../pane/types'

const cursor = $state({ path: '/x/a.txt' })
let dispose: (() => void) | null = null

function start(volumeId = 'root'): void {
  const pane = {
    getPathUnderCursor: () => cursor.path,
    getErrorState: () => null,
  } as unknown as FilePaneAPI
  dispose = $effect.root(() => {
    initQuickLookFollow({ getFocusedPane: () => 'left', getPaneRef: () => pane, getPaneVolumeId: () => volumeId })
  })
  flushSync()
}

/** Moves the cursor to `path` and lets the effect see it. */
function moveTo(path: string): void {
  cursor.path = path
  flushSync()
}

async function drain(): Promise<void> {
  for (let i = 0; i < 5; i++) await Promise.resolve()
}

beforeEach(() => {
  vi.useFakeTimers()
  vi.clearAllMocks()
  quickLookSetPath.mockResolvedValue({ kind: 'shown' })
  cursor.path = '/x/a.txt'
  quickLookState.isOpen = true
})

afterEach(() => {
  dispose?.()
  dispose = null
  quickLookState.isOpen = false
  vi.useRealTimers()
})

describe('Quick Look follow', () => {
  it('re-targets the panel to a file inside an archive once the cursor rests a little longer', () => {
    start()
    vi.advanceTimersByTime(150)
    vi.clearAllMocks()

    moveTo('/x/photos.zip/a.jpg')
    vi.advanceTimersByTime(150)
    expect(quickLookSetPath).not.toHaveBeenCalled()
    vi.advanceTimersByTime(200)
    expect(quickLookSetPath).toHaveBeenCalledWith('/x/photos.zip/a.jpg', 'root')
  })

  it('asks for the last entry only while the cursor steps through an archive', () => {
    start()
    vi.advanceTimersByTime(150)
    vi.clearAllMocks()

    for (const name of ['a.jpg', 'b.jpg', 'c.jpg', 'd.jpg']) {
      moveTo(`/x/photos.zip/${name}`)
      vi.advanceTimersByTime(150)
    }
    vi.advanceTimersByTime(300)

    expect(quickLookSetPath).toHaveBeenCalledTimes(1)
    expect(quickLookSetPath).toHaveBeenCalledWith('/x/photos.zip/d.jpg', 'root')
  })

  it('keeps the quick pace for an ordinary file, the archive file itself included', () => {
    start()
    vi.advanceTimersByTime(150)
    vi.clearAllMocks()

    moveTo('/x/photos.zip')
    vi.advanceTimersByTime(150)
    expect(quickLookSetPath).toHaveBeenCalledWith('/x/photos.zip', 'root')
  })

  it('waits longer on a phone, since every file there is copied over before it shows', () => {
    start('mtp-1:1')
    vi.advanceTimersByTime(350)
    vi.clearAllMocks()

    moveTo('/DCIM/IMG_0002.jpg')
    vi.advanceTimersByTime(150)
    expect(quickLookSetPath).not.toHaveBeenCalled()
    vi.advanceTimersByTime(200)
    expect(quickLookSetPath).toHaveBeenCalledWith('/DCIM/IMG_0002.jpg', 'mtp-1:1')
  })

  it('says an entry is too big for Quick Look when the backend refuses it', async () => {
    quickLookSetPath.mockResolvedValue({ kind: 'tooLarge', size: 120_000_000, limit: 50_000_000 })
    start()
    moveTo('/x/videos.zip/huge.mov')
    vi.advanceTimersByTime(350)
    await drain()

    expect(showQuickLookTooLarge).toHaveBeenCalledWith(120_000_000, 50_000_000, '/x/videos.zip/huge.mov')
  })

  it('raises no toast once the panel closed while the copy was on its way', async () => {
    let answer!: (outcome: unknown) => void
    quickLookSetPath.mockReturnValue(new Promise((resolve) => (answer = resolve)))
    start()
    moveTo('/x/videos.zip/huge.mov')
    vi.advanceTimersByTime(350)

    quickLookState.isOpen = false
    flushSync()
    answer({ kind: 'tooLarge', size: 2, limit: 1 })
    await drain()

    expect(showQuickLookTooLarge).not.toHaveBeenCalled()
  })
})
