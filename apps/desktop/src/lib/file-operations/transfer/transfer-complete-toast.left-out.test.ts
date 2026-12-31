// What the completion toast says of items the operation left out before it began, and of the originals
// "Move into the archive" kept.

import { describe, expect, it } from 'vitest'
import type { SkipReasonCount } from '#lib/ipc/bindings.js'
import {
  composeTransferCompleteToast,
  planCompletionToasts,
  type TransferCompleteToastInput,
} from './transfer-complete-toast'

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

it('says nothing more when every item had left and the notice said so (#2528)', () => {
  const skipReasons: SkipReasonCount[] = [{ reason: 'sourceGone', count: 2 }]
  const input = { operationType: 'move' as const, filesProcessed: 2, filesSkipped: 2, skipReasons }
  const plan = (nothingLeft: boolean) =>
    planCompletionToasts({ ...input, nothingLeft }, { keptOpen: false, doneToasts: true })
  expect(plan(false).message).not.toBeNull()
  expect(plan(true).message).toBeNull()
})

it('counts the empty folders a delete took beside an item that had left', () => {
  const skipReasons: SkipReasonCount[] = [{ reason: 'sourceGone', count: 1 }]
  const input = { operationType: 'delete' as const, filesProcessed: 1, filesSkipped: 1, foldersRemoved: 1, skipReasons }
  expect(planCompletionToasts(input, { keptOpen: false, doneToasts: true })).toMatchObject({
    level: 'success',
    message: 'Delete complete: 1 empty folder\n1 item was gone by the time this started.',
  })
})

it('counts what a compress packed when nobody can tell whether a file or a folder left', () => {
  const skipReasons: SkipReasonCount[] = [{ reason: 'sourceGone', count: 1 }]
  const input = { operationType: 'compress' as const, filesProcessed: 6, filesSkipped: 1, skipReasons }
  const topLevelSkipped = { files: 0, folders: 0, kindUnknown: 1 }
  const said = (fileCount: number, folderCount: number) =>
    composeTransferCompleteToast({ ...input, fileCount, folderCount, topLevelSkipped }).split('\n')[0]
  expect(said(1, 1)).toBe('Compressed 5 files.')
  expect(said(3, 0)).toBe('Compressed 2 files.')
})

it('never calls a folder moved that something in it kept (#2528)', () => {
  const skipReasons: SkipReasonCount[] = [{ reason: 'linkNotHeld', count: 1 }]
  const input = { filesProcessed: 4, filesSkipped: 1, fileCount: 0, folderCount: 1, skipReasons }
  const topLevelSkipped = { files: 0, folders: 0, kindUnknown: 0, foldersKept: 1 }
  const said = composeTransferCompleteToast({ operationType: 'move', ...input, topLevelSkipped })
  expect(said).toBe('Move complete: moved 3 files.\nSkipped 1 item because the destination can’t hold links.')
})

it('leaves what “Move into the archive” kept to its own toast, and out of the count', () => {
  const skipReasons: SkipReasonCount[] = [{ reason: 'originalKept', count: 1 }]
  const input = { filesProcessed: 5, filesSkipped: 1, skipReasons }
  expect(composeTransferCompleteToast({ operationType: 'delete', ...input })).toBe('Delete complete: 4 files')
  expect(composeTransferCompleteToast({ operationType: 'trash', ...input })).toBe('Moved 4 items to trash')
})

describe('a copy of only some files (#707)', () => {
  const copied = { operationType: 'copy' as const, filesSkipped: 0, fileCount: 100, folderCount: 0 }
  const plan = (input: Partial<TransferCompleteToastInput>, keptOpen = false, doneToasts = true) =>
    planCompletionToasts({ ...copied, filesProcessed: 12, ...input }, { keptOpen, doneToasts })
  const LEFT_OUT = 'Your filter left out 88 files.'

  it('counts what landed, and says how many files the filter left out', () => {
    const topLevelSkipped = { files: 88, folders: 0, kindUnknown: 0 }
    expect(plan({ topLevelSkipped, leftOutByFilter: 88 })).toMatchObject({
      level: 'success',
      message: `Copied 12 files.\n${LEFT_OUT}`,
    })
    expect(plan({ topLevelSkipped: { ...topLevelSkipped, files: 1 }, fileCount: 13, leftOutByFilter: 1 }).message).toBe(
      'Copied 12 files.\nYour filter left out 1 file.',
    )
  })

  it('counts files alone when nobody says which picked ones it left out', () => {
    expect(plan({ topLevelSkipped: null, leftOutByFilter: 88 }).message).toBe(
      `Copy complete: copied 12 files.\n${LEFT_OUT}`,
    )
  })

  it('names the folders too, whatever was left out inside them', () => {
    const input = { fileCount: 0, folderCount: 1, leftOutByFilter: 1234 }
    expect(plan(input).message).toBe('Copied 1 folder.\nYour filter left out 1,234 files.')
  })

  it('keeps apart what was already there', () => {
    const topLevelSkipped = { files: 90, folders: 0, kindUnknown: 0 }
    const message = plan({ filesSkipped: 2, topLevelSkipped, leftOutByFilter: 88 }).message
    expect(message?.split('\n')).toEqual([expect.stringMatching(/10 files.*skipped 2/i), LEFT_OUT])
  })

  it('speaks where clean completions are silenced, and leaves it to a done state that says it', () => {
    const input = { topLevelSkipped: { files: 88, folders: 0, kindUnknown: 0 }, leftOutByFilter: 88 }
    expect(plan(input, false, false).message).toContain(LEFT_OUT)
    expect(plan({ ...input, leftOutByFilter: 0 }, false, false).message).toBeNull()
    expect(plan(input, true).message).toBeNull()
  })

  it('says that nothing was copied when it left out every file', () => {
    for (const topLevelSkipped of [{ files: 88, folders: 0, kindUnknown: 0 }, null]) {
      expect(plan({ filesProcessed: 0, fileCount: 88, topLevelSkipped, leftOutByFilter: 88 })).toMatchObject({
        level: 'info',
        message: `Nothing copied\n${LEFT_OUT}`,
      })
    }
  })
})

describe('"Copy the rest" and "Move the rest"', () => {
  it('say the files the stopped job brought are already there, and never that they were skipped', () => {
    const input = { filesProcessed: 5, filesSkipped: 3, filesBroughtBefore: 3, fileCount: 5, folderCount: 0 }
    const said = composeTransferCompleteToast({ operationType: 'copy', ...input })
    expect(said).toContain('3 files were already there.')
    expect(said).not.toMatch(/skipped/i)
  })

  it('say that a move left the originals of those files where they were, so they’re in both places', () => {
    const input = { filesProcessed: 3000, filesSkipped: 341, filesBroughtBefore: 341 }
    expect(composeTransferCompleteToast({ operationType: 'move', ...input })).toBe(
      'Move complete: moved 2,659 files. 341 files that arrived before the move stopped are still in both places.',
    )
  })

  it('never sound like one file told twice when a skip comes beside a kept original', () => {
    const said = composeTransferCompleteToast({
      operationType: 'move',
      filesProcessed: 6,
      filesSkipped: 2,
      filesBroughtBefore: 1,
    })
    expect(said).toBe(
      'Move complete: moved 4, skipped 1. 1 file was already at the target. ' +
        '1 file that arrived before the move stopped is still in both places.',
    )
  })

  it('count every picked file at the target, the ones the stopped job brought included', () => {
    const input = { filesProcessed: 3000, filesSkipped: 362, filesBroughtBefore: 361 }
    expect(composeTransferCompleteToast({ operationType: 'copy', ...input })).toBe(
      'Copy complete: copied 2,638, skipped 1. All 3,000 of your selected files are now at the target. 361 files were already there.',
    )
  })
})
