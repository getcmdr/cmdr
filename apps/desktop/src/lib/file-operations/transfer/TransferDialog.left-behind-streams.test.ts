/**
 * The transfer dialog says, before anything is copied or moved, that the destination's drive can't
 * store some items' extra data (#1841), and never blocks the transfer over it.
 */

import { describe, expect, it, onTestFinished, vi } from 'vitest'
import { withPlatform } from '#lib/platform/test-platform.js'
import {
  MINTED_ID,
  findStreamLeftBehindMock,
  flushMicrotasks,
  mountDialog,
  scanCompleteCb,
} from './test-transfer-dialog-harness'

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
