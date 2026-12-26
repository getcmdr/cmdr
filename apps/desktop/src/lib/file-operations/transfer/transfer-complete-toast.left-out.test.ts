// What the completion toast says of items the operation left out before it began, and of the originals
// "Move into the archive" kept.

import { describe, expect, it } from 'vitest'
import type { SkipReasonCount } from '#lib/ipc/bindings.js'
import { composeTransferCompleteToast, planCompletionToasts } from './transfer-complete-toast'

describe('items that were gone before the operation started (#2528)', () => {
  const gone = (count: number): SkipReasonCount[] => [{ reason: 'sourceGone', count }]
  const unknown = (kindUnknown: number) => ({ files: 0, folders: 0, kindUnknown })
  const ONE = '1 item was gone by the time this started.'
  const TWO = '2 items were gone by the time this started.'

  it('says so, and counts only what the operation did', () => {
    const input = { filesProcessed: 3, filesSkipped: 1, fileCount: 3, folderCount: 0, skipReasons: gone(1) }
    const topLevelSkipped = unknown(1)
    const said = (operationType: 'copy' | 'move' | 'delete' | 'trash') =>
      composeTransferCompleteToast({ operationType, ...input, topLevelSkipped })
    expect(said('copy')).toBe(`Copied 2 files.\n${ONE}`)
    expect(said('move')).toBe(`Moved 2 files.\n${ONE}`)
    expect(said('delete')).toBe(`Delete complete: 2 files\n${ONE}`)
    expect(said('trash')).toBe(`Moved 2 items to trash\n${ONE}`)
  })

  it('counts files alone when nobody can tell whether a file or a folder left', () => {
    const input = { filesProcessed: 6, filesSkipped: 2, fileCount: 2, folderCount: 2, skipReasons: gone(2) }
    const said = composeTransferCompleteToast({ operationType: 'copy', ...input, topLevelSkipped: unknown(2) })
    expect(said).not.toContain('folder')
    expect(said.split('\n')).toEqual([expect.stringContaining('4 files'), TWO])
  })

  it('says that nothing was done when they all left, whatever the operation', () => {
    const input = { filesProcessed: 2, filesSkipped: 2, fileCount: 2, folderCount: 0, skipReasons: gone(2) }
    const said = (operationType: 'copy' | 'delete' | 'trash') =>
      planCompletionToasts(
        { operationType, ...input, topLevelSkipped: unknown(2) },
        { keptOpen: false, doneToasts: false },
      )
    expect(said('copy')).toMatchObject({ level: 'info', message: `Nothing copied\n${TWO}` })
    expect(said('delete')).toMatchObject({ level: 'info', message: `Nothing deleted\n${TWO}` })
    expect(said('trash')).toMatchObject({ level: 'info', message: `Nothing moved to the trash\n${TWO}` })
  })
})

it('leaves what “Move into the archive” kept to its own toast, and out of the count', () => {
  const skipReasons: SkipReasonCount[] = [{ reason: 'originalKept', count: 1 }]
  const input = { filesProcessed: 5, filesSkipped: 1, skipReasons }
  expect(composeTransferCompleteToast({ operationType: 'delete', ...input })).toBe('Delete complete: 4 files')
  expect(composeTransferCompleteToast({ operationType: 'trash', ...input })).toBe('Moved 4 items to trash')
})
