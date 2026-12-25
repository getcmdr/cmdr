import { describe, it, expect, beforeAll, afterAll } from 'vitest'
import type { OutOfReach, OutOfReachItems, WriteCompleteEvent } from '#lib/ipc/bindings.js'
import { _setLocaleForTests } from '#lib/intl/locale.js'
import { composeOutOfReachToast } from './out-of-reach-toast'
import { composeTransferCompleteToast, planCompletionToasts } from './transfer-complete-toast'
import { doneSkippedLines, doneTitle } from './transfer-done-summary'

beforeAll(() => {
  _setLocaleForTests('en-US')
})
afterAll(() => {
  _setLocaleForTests(null)
})

const TIP = 'To reach every item on a network share, connect to it directly in Cmdr, or rename the item on the server.'

/** `count` items, the first three named. */
function items(count: number): OutOfReachItems {
  const named = ['café.txt', 'naïve.md', 'über.txt'].slice(0, count).map((name) => ({ name, folderName: 'letters' }))
  return { itemCount: count, named }
}

function left(parts: Partial<OutOfReach>): OutOfReach {
  return { unreached: null, namesTaken: null, foldersKept: 0, skippedFiles: 0, ...parts }
}

describe('the warning about items no path reaches', () => {
  it('says nothing when everything was in reach', () => {
    expect(composeOutOfReachToast('move', null)).toBeNull()
  })

  it('names the item a move or a delete left, with its folder, why, and what to do', () => {
    for (const operationType of ['move', 'delete'] as const) {
      expect(composeOutOfReachToast(operationType, left({ unreached: items(1) }))).toBe(
        '“café.txt” in “letters” is still where it was, and so is the folder holding it. This computer can’t open it by its name: often, another item there has a name that looks the same. ' +
          TIP,
      )
    }
  })

  it('says a copy or an archive is without the item', () => {
    expect(composeOutOfReachToast('compress', left({ unreached: items(1) }))).toContain('was left out.')
  })

  it('names the first few of many and counts the rest', () => {
    expect(composeOutOfReachToast('copy', left({ unreached: items(1_204) }))).toContain(
      '1,204 items were left out: “café.txt” in “letters”, “naïve.md” in “letters”, “über.txt” in “letters”, and 1,201 more.',
    )
  })

  it('says why an incoming item was not brought, beside what stayed', () => {
    const toast = composeOutOfReachToast('move', left({ unreached: items(1), namesTaken: items(2) }))
    expect(toast).toContain('is still where it was')
    expect(toast).toContain('2 items are in the way of items with names that look the same')
  })
})

describe('the completion beside it', () => {
  const plan = (input: Parameters<typeof planCompletionToasts>[0]) =>
    planCompletionToasts(input, { keptOpen: false, doneToasts: false })

  it('never says a folder was moved while something of it is still there', () => {
    const move = {
      operationType: 'move' as const,
      filesProcessed: 3,
      filesSkipped: 1,
      fileCount: 0,
      folderCount: 1,
      outOfReach: left({ unreached: items(1), foldersKept: 1, skippedFiles: 1 }),
    }
    expect(composeTransferCompleteToast(move)).toBe('Move complete: moved 2 files.')
    expect(composeTransferCompleteToast({ ...move, folderCount: 3 })).toBe('Moved 2 folders.')
    expect(plan(move).level).toBe('warn')
  })

  it('never says an item it could not reach was there already', () => {
    const event = {
      operationType: 'copy',
      filesProcessed: 3,
      filesSkipped: 1,
      outOfReach: left({ unreached: items(1), skippedFiles: 1 }),
    } as WriteCompleteEvent
    expect(doneTitle('copy', event)).toBe('Copied 2 files')
    expect(doneSkippedLines(event)).toEqual([])
    expect(doneSkippedLines({ ...event, filesProcessed: 4, filesSkipped: 2 }).join('\n')).toContain('1 file')
  })

  it('counts a broken link, a file that was there, and one out of reach each once', () => {
    const event = {
      operationType: 'copy',
      filesProcessed: 6,
      filesSkipped: 3,
      skipReasons: [{ reason: 'brokenLink', count: 1 }],
      outOfReach: left({ unreached: items(1), skippedFiles: 1 }),
    } as WriteCompleteEvent
    expect(doneTitle('copy', event)).toBe('Copied 3 files')
    expect(doneSkippedLines(event)).toEqual([
      'Skipped 1 file that already existed',
      'Skipped 1 item because of a broken symbolic link.',
    ])
  })

  it('counts what a compress packed, beside a link it left out for another reason', () => {
    const event = {
      operationType: 'compress',
      filesProcessed: 4,
      filesSkipped: 2,
      leftOut: { itemCount: 1, names: ['shortcut'], reason: 'links' },
      outOfReach: left({ unreached: items(1), skippedFiles: 1 }),
    } as WriteCompleteEvent
    expect(doneTitle('compress', event)).toContain('2 files')
    expect(doneSkippedLines(event).join('\n')).toContain('shortcut')
    expect(doneSkippedLines(event).join('\n')).not.toContain('café.txt')
  })

  it('leaves the word to the warning when nothing else went', () => {
    const nothing = plan({
      operationType: 'delete',
      filesProcessed: 0,
      filesSkipped: 0,
      outOfReach: left({ unreached: items(1) }),
    })
    expect(nothing.message).toBeNull()
    expect(nothing.outOfReach).not.toBeNull()
  })
})
