import { describe, it, expect } from 'vitest'
import { planCompletionToasts, type TransferCompleteToastInput } from './transfer-complete-toast'

describe('items out of an archive that holds files nobody could see', () => {
  const out = (
    unlistedInArchive: number,
    over: Partial<TransferCompleteToastInput> = {},
  ): TransferCompleteToastInput => ({
    operationType: 'copy',
    filesProcessed: 3,
    filesSkipped: 0,
    fileCount: 1,
    folderCount: 1,
    unlistedInArchive,
    ...over,
  })
  const plain = { keptOpen: false, doneToasts: true }

  it('says how many are still in there and to keep the archive, and warns', () => {
    expect(planCompletionToasts(out(1), plain)).toMatchObject({
      message:
        'Copied 1 file and 1 folder. 1 file is still in the archive, because its name isn’t safe to use. Keep the archive so you don’t lose it.',
      level: 'warn',
    })
    expect(planCompletionToasts(out(1204, { operationType: 'move' }), plain).message).toBe(
      'Moved 1 file and 1 folder. 1,204 files are still in the archive, because their names aren’t safe to use. Keep the archive so you don’t lose them.',
    )
  })

  it('says it on a line of its own after a synchronize run, whose outcome ends without a period', () => {
    expect(planCompletionToasts(out(1, { operationType: 'sync' }), plain)).toMatchObject({
      message:
        'Synchronized 3 files\n1 file is still in the archive, because its name isn’t safe to use. Keep the archive so you don’t lose it.',
      level: 'warn',
    })
  })

  it('says nothing about an archive that showed everything', () => {
    expect(planCompletionToasts(out(0), plain)).toMatchObject({
      message: 'Copied 1 file and 1 folder.',
      level: 'success',
    })
  })

  it('still speaks with the done notifications off, and beside a dialog kept open', () => {
    expect(planCompletionToasts(out(1), { keptOpen: false, doneToasts: false }).message).not.toBeNull()
    expect(planCompletionToasts(out(1), { keptOpen: true, doneToasts: true }).message).not.toBeNull()
  })
})
