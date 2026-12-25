/** What the completion toast says about each reason an item was left out for, beside the skips no reason explains. */

import { describe, expect, it } from 'vitest'
import type { SkipReasonCount } from '#lib/ipc/bindings.js'
import { composeTransferCompleteToast } from './transfer-complete-toast'

describe('the reasons in a completion toast', () => {
  it('says a link that goes in circles was left out, never that it was already at the target (#2339)', () => {
    const skipReasons = (count: number): SkipReasonCount[] => [{ reason: 'linkLoop', count }]
    const input = { filesProcessed: 3, filesSkipped: 1, fileCount: 0, folderCount: 1, skipReasons: skipReasons(1) }
    expect(composeTransferCompleteToast({ operationType: 'move', ...input })).toBe(
      'Moved 1 folder.\nSkipped 1 link that leads back to a folder it’s in.',
    )
    const two = { ...input, filesSkipped: 2, skipReasons: skipReasons(2) }
    expect(composeTransferCompleteToast({ operationType: 'copy', ...two }).split('\n')[1]).toBe(
      'Skipped 2 links that lead back to folders they’re in.',
    )
  })

  it('says only once that Locked items stayed, and still counts a clash beside them (#2339)', () => {
    const input = { filesProcessed: 5, filesSkipped: 3, fileCount: 1, folderCount: 1 }
    const locked = {
      operationType: 'move' as const,
      ...input,
      lockedKept: { skipped: 1, systemLocked: 0 },
      skipReasons: [{ reason: 'locked', count: 3 }] satisfies SkipReasonCount[],
    }
    const said = composeTransferCompleteToast(locked)
    expect(said).toBe('Moved 1 file and 1 folder. 1 locked item stayed where it was.')
    expect(composeTransferCompleteToast({ ...locked, filesProcessed: 6, filesSkipped: 4 })).toContain(
      'skipped 1 file (already at the target)',
    )
  })
})
