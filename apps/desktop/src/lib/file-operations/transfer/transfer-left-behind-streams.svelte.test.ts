/**
 * The dialog's line about extra data a destination can't store: asked on Windows once the scan is
 * done, and shown only for the scan and destination it answers for.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushSync } from 'svelte'
import { withPlatform } from '#lib/platform/test-platform.js'

const findStreamLeftBehind =
  vi.fn<(asked: { previewId: string; volumeId: string; path: string }) => Promise<string | null>>()
vi.mock('#lib/tauri-commands/index.js', () => ({
  findStreamLeftBehind: (previewId: string, volumeId: string, path: string) =>
    findStreamLeftBehind({ previewId, volumeId, path }),
}))

const { TIME_TO_NOTICE_MS, createNoticedLine, createTransferLeftBehindStreams } =
  await import('./transfer-left-behind-streams.svelte')

let cleanup: (() => void) | null = null
let undoPlatform: (() => void) | null = null

beforeEach(() => {
  vi.useFakeTimers()
  findStreamLeftBehind.mockReset()
  undoPlatform = withPlatform('windows')
})

afterEach(() => {
  cleanup?.()
  cleanup = null
  undoPlatform?.()
  vi.useRealTimers()
})

function track(previewId: string | null = 'scan-1') {
  const deps = $state({ previewId, path: 'D:/' })
  let streams!: ReturnType<typeof createTransferLeftBehindStreams>
  cleanup = $effect.root(() => {
    streams = createTransferLeftBehindStreams({
      getFinishedPreviewId: () => deps.previewId,
      getVolumeId: () => 'stick',
      getPath: () => deps.path,
      getDestroyed: () => false,
    })
  })
  flushSync()
  return { deps, streams }
}

async function settle(): Promise<void> {
  await vi.advanceTimersByTimeAsync(300)
}

describe('the extra data a destination can’t store', () => {
  it('names an item once the scan is done and the drive can’t hold its extra data', async () => {
    findStreamLeftBehind.mockResolvedValue('ads.txt')
    const { deps, streams } = track(null)
    await settle()
    expect(findStreamLeftBehind).not.toHaveBeenCalled()
    deps.previewId = 'scan-1'
    flushSync()
    await settle()
    expect(findStreamLeftBehind).toHaveBeenCalledWith({ previewId: 'scan-1', volumeId: 'stick', path: 'D:/' })
    expect(streams.warning?.example).toBe('ads.txt')
  })

  it('forgets the answer once another destination is typed, until that one answers', async () => {
    findStreamLeftBehind.mockResolvedValueOnce('ads.txt').mockResolvedValueOnce(null)
    const { deps, streams } = track()
    await settle()
    expect(streams.warning?.example).toBe('ads.txt')
    deps.path = 'C:/backup'
    flushSync()
    expect(streams.warning).toBeNull()
    await settle()
    expect(streams.warning).toBeNull()
  })

  it('says nothing when the question gets no answer', async () => {
    findStreamLeftBehind.mockRejectedValue(new Error('no backend'))
    const { streams } = track()
    await settle()
    expect(streams.warning).toBeNull()
  })

  it('asks nothing where no file holds such data', async () => {
    undoPlatform?.()
    undoPlatform = withPlatform('macos')
    track()
    await settle()
    expect(findStreamLeftBehind).not.toHaveBeenCalled()
  })
})

describe('a line the person had the time to notice', () => {
  function trackLine() {
    let line = $state.raw<{ example: string } | null>(null)
    let noticed!: ReturnType<typeof createNoticedLine<{ example: string }>>
    cleanup = $effect.root(() => {
      noticed = createNoticedLine(() => line)
    })
    const show = (next: { example: string } | null) => {
      line = next
      flushSync()
    }
    flushSync()
    return { show, noticed }
  }

  it('counts only once it has been there for a while', async () => {
    const { show, noticed } = trackLine()
    show({ example: 'ads.txt' })
    await vi.advanceTimersByTimeAsync(TIME_TO_NOTICE_MS - 1)
    expect(noticed.current).toBeNull()
    await vi.advanceTimersByTimeAsync(1)
    expect(noticed.current?.example).toBe('ads.txt')
  })

  it('starts over when it goes, or becomes another one', async () => {
    const { show, noticed } = trackLine()
    show({ example: 'ads.txt' })
    await vi.advanceTimersByTimeAsync(TIME_TO_NOTICE_MS)
    show({ example: 'other.txt' })
    expect(noticed.current).toBeNull()
    await vi.advanceTimersByTimeAsync(TIME_TO_NOTICE_MS - 1)
    show(null)
    await vi.advanceTimersByTimeAsync(TIME_TO_NOTICE_MS)
    expect(noticed.current).toBeNull()
  })
})
