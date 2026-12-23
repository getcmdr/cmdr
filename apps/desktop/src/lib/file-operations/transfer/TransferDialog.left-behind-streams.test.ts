/**
 * The transfer dialog says, before anything is copied or moved, that the destination's drive can't
 * store some items' extra data (#1841), and never blocks the transfer over it.
 */

import { beforeEach, describe, expect, it, onTestFinished, vi } from 'vitest'
import { withPlatform } from '#lib/platform/test-platform.js'
import type { TransferConfirmPayload, TransferConfirmer } from '#lib/file-explorer/pane/dialogs/dialog-props.js'
import {
  MINTED_ID,
  findStreamLeftBehindMock,
  flushMicrotasks,
  mountDialog,
  scanCompleteCb,
} from './test-transfer-dialog-harness'
// ❗ After the harness, whose IPC doubles this module has to find.
import { TIME_TO_NOTICE_MS } from './transfer-left-behind-streams.svelte.js'

/** A destination on the harness's `ext` volume. */
const EXT_DEST = '/Volumes/External/dest'

const line = () => document.querySelector('[data-left-behind-streams]')?.textContent.trim() ?? null

async function finishScan(): Promise<void> {
  await flushMicrotasks()
  scanCompleteCb?.({ previewId: MINTED_ID, filesTotal: 2, dirsTotal: 0, bytesTotal: 20, dedupBytesTotal: 20 })
  await flushMicrotasks()
}

describe('extra data the destination can’t store', () => {
  it.each([
    ['copy', 'The copies won’t have it.'],
    ['move', 'A move loses it.'],
  ] as const)('is said before a %s starts', async (operationType, ending) => {
    onTestFinished(withPlatform('windows'))
    findStreamLeftBehindMock.mockResolvedValueOnce('ads.txt')
    mountDialog({ operationType, currentVolumeId: 'ext', destinationPath: EXT_DEST })
    await flushMicrotasks()
    expect(findStreamLeftBehindMock).not.toHaveBeenCalled()

    await finishScan()

    await vi.waitFor(() => {
      expect(line()).toBe(
        `This drive can’t store the extra data some apps keep with files (alternate data streams), like with “ads.txt”. ${ending}`,
      )
    })
  })

  it('stays away when nothing would be left behind', async () => {
    onTestFinished(withPlatform('windows'))
    mountDialog({ operationType: 'copy', currentVolumeId: 'ext', destinationPath: EXT_DEST })
    await finishScan()
    await vi.waitFor(() => {
      expect(findStreamLeftBehindMock).toHaveBeenCalledOnce()
    })
    await flushMicrotasks()
    expect(line()).toBeNull()
  })
})

/**
 * A move deletes an original that would lose something only when the person was told, which means
 * that the line was on screen when they confirmed (#2325). Everything else counts as not told.
 */
describe('whether the person was warned', () => {
  const LINE = 'ads.txt'
  let press: TransferConfirmer | null = null

  // How long the line has been there is what counts, so no test leaves that to the clock: this
  // one ticks in small steps, however long the machine takes over each.
  beforeEach(() => {
    vi.useFakeTimers({ shouldAdvanceTime: true })
    onTestFinished(() => {
      vi.useRealTimers()
    })
  })

  function mountMove(operationType: 'copy' | 'move' = 'move') {
    onTestFinished(withPlatform('windows'))
    const onConfirm = vi.fn<(payload: TransferConfirmPayload) => void>()
    const target = mountDialog({
      operationType,
      currentVolumeId: 'ext',
      destinationPath: EXT_DEST,
      onConfirm,
      registerConfirmer: (confirm: TransferConfirmer) => {
        press = confirm
        return () => {}
      },
    })
    return { target, onConfirm }
  }

  async function lineShows(): Promise<void> {
    await finishScan()
    await vi.waitFor(() => {
      expect(line()).toContain(LINE)
    })
  }

  /** The person looks at the line for as long as it takes to count. */
  async function lineIsNoticed(): Promise<void> {
    await lineShows()
    await vi.advanceTimersByTimeAsync(TIME_TO_NOTICE_MS)
  }

  const enter = (target: HTMLElement) =>
    target
      .querySelector('input')
      ?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))

  async function confirmed(onConfirm: ReturnType<typeof mountMove>['onConfirm']): Promise<TransferConfirmPayload> {
    await vi.waitFor(() => {
      expect(onConfirm).toHaveBeenCalledOnce()
    })
    return onConfirm.mock.calls[0][0]
  }

  it('is a yes for a move confirmed with the line on screen', async () => {
    findStreamLeftBehindMock.mockResolvedValueOnce(LINE)
    const { target, onConfirm } = mountMove()
    await lineIsNoticed()
    enter(target)
    expect((await confirmed(onConfirm)).warnedOfLostStreams).toBe(true)
  })

  it('is a no when Enter was on its way as the line came up', async () => {
    findStreamLeftBehindMock.mockResolvedValueOnce(LINE)
    const { target, onConfirm } = mountMove()
    await lineShows()
    enter(target)
    expect((await confirmed(onConfirm)).warnedOfLostStreams).toBeUndefined()
  })

  it('is a no while the look is still running, even when it finds something a moment later', async () => {
    let answer: (example: string) => void = () => {}
    findStreamLeftBehindMock.mockImplementationOnce(() => new Promise((resolve) => (answer = resolve)))
    const { target, onConfirm } = mountMove()
    await finishScan()
    await vi.waitFor(() => {
      expect(findStreamLeftBehindMock).toHaveBeenCalled()
    })
    enter(target)
    answer(LINE)
    expect((await confirmed(onConfirm)).warnedOfLostStreams).toBeUndefined()
  })

  it('is a no when nothing would be lost', async () => {
    const { target, onConfirm } = mountMove()
    await finishScan()
    await vi.waitFor(() => {
      expect(findStreamLeftBehindMock).toHaveBeenCalled()
    })
    await flushMicrotasks()
    enter(target)
    expect((await confirmed(onConfirm)).warnedOfLostStreams).toBeUndefined()
  })

  it('is a no when a tool presses Confirm, whatever the dialog shows', async () => {
    findStreamLeftBehindMock.mockResolvedValueOnce(LINE)
    const { onConfirm } = mountMove()
    await lineIsNoticed()
    await press?.(undefined)
    expect((await confirmed(onConfirm)).warnedOfLostStreams).toBeUndefined()
  })

  it('has nothing to say for a copy, which loses nothing', async () => {
    findStreamLeftBehindMock.mockResolvedValueOnce(LINE)
    const { target, onConfirm } = mountMove('copy')
    await lineIsNoticed()
    enter(target)
    expect((await confirmed(onConfirm)).warnedOfLostStreams).toBeUndefined()
  })
})
