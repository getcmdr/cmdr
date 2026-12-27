/**
 * What the completion toast says about originals that stay for what they wear: after a move into a
 * zip, after a move to a drive that can't store all of it, and after "Move into the archive".
 */

import { describe, it, expect, beforeAll, afterAll } from 'vitest'
import { withPlatform } from '#lib/platform/test-platform.js'
import { composeTransferCompleteToast, planCompletionToasts } from './transfer-complete-toast'
import { _setLocaleForTests } from '#lib/intl/locale.js'

beforeAll(() => {
  _setLocaleForTests('en-US')
})
afterAll(() => {
  _setLocaleForTests(null)
})

describe('a move that kept originals for what they wear', () => {
  it('counts the originals a drive can’t store all of, which nobody was warned about', () => {
    const moved = (streamsKeptCount: number) =>
      composeTransferCompleteToast({
        operationType: 'move',
        filesProcessed: 4,
        filesSkipped: 0,
        fileCount: 3,
        folderCount: 0,
        appearedDuringMove: {
          itemCount: 0,
          changedCount: 0,
          unprovenCount: 0,
          undatedCount: 0,
          notHeldCount: 0,
          streamsKeptCount,
          archiveUnconfirmed: false,
          folderName: 'Work',
          folderCount: 1,
        },
      })
    expect(moved(1)).toBe(
      'Moved 3 files. 1 item stays where it is, in “Work”: the destination drive can’t store its extra data from other apps (alternate data streams).',
    )
    expect(moved(2)).toContain(
      '2 items stay where they are, in “Work”: the destination drive can’t store their extra data',
    )
  })

  it('says after a move into a zip which originals the archive has no place for', () => {
    expect(
      composeTransferCompleteToast({
        operationType: 'archive_edit',
        filesProcessed: 4,
        filesSkipped: 0,
        appearedDuringMove: {
          itemCount: 0,
          changedCount: 0,
          unprovenCount: 0,
          undatedCount: 0,
          notHeldCount: 2,
          streamsKeptCount: 0,
          archiveUnconfirmed: false,
          folderName: 'Work',
          folderCount: 1,
        },
      }),
    ).toContain('2 items stay where they are, in “Work”: the archive doesn’t hold their tags or other attributes.')
  })
})

describe('a "Move into the archive" delete that kept originals', () => {
  const kept = {
    itemCount: 0,
    changedCount: 0,
    unprovenCount: 0,
    undatedCount: 0,
    notHeldCount: 0,
    streamsKeptCount: 0,
    archiveUnconfirmed: false,
    folderName: 'Work',
    folderCount: 1,
  }
  const quiet = { keptOpen: false, doneToasts: true }

  it('says what stayed and why in a toast of its own, beside the count', () => {
    const plan = planCompletionToasts(
      {
        operationType: 'delete',
        filesProcessed: 5,
        filesSkipped: 0,
        appearedDuringMove: { ...kept, itemCount: 1, changedCount: 2 },
      },
      quiet,
    )
    expect(plan.message).toBe('Delete complete: 5 files')
    expect(plan.kept).toBe(
      '1 item appeared in “Work” during the move and stays there. 2 items changed during the move and stay where they are, in “Work”.',
    )
  })

  it('says only that when nothing went', () => {
    const plan = planCompletionToasts(
      {
        operationType: 'delete',
        filesProcessed: 0,
        filesSkipped: 0,
        appearedDuringMove: { ...kept, unprovenCount: 1 },
      },
      quiet,
    )
    expect(plan.message).toBeNull()
    expect(plan.kept).toBe(
      '1 item stays where it is, in “Work”: Cmdr couldn’t tell whether it changed during the move.',
    )
  })

  it('says it for a trash too, when nothing remembers what was packed', () => {
    const plan = planCompletionToasts(
      {
        operationType: 'trash',
        filesProcessed: 0,
        filesSkipped: 0,
        fileCount: 0,
        folderCount: 1,
        topLevelSkipped: { files: 0, folders: 1, kindUnknown: 0 },
        appearedDuringMove: { ...kept, unprovenCount: 1 },
      },
      quiet,
    )
    expect(plan.message).toBeNull()
    expect(plan.kept).toBe(
      '1 item stays where it is, in “Work”: Cmdr couldn’t tell whether it changed during the move.',
    )
  })

  it('makes no fuss about a changed file a trash kept, and never calls its folder moved', () => {
    const trash = { operationType: 'trash', filesSkipped: 0, fileCount: 0, folderCount: 1 } as const
    const stayed = { files: 0, folders: 1, kindUnknown: 0 }
    const some = planCompletionToasts({ ...trash, filesProcessed: 1, topLevelSkipped: stayed }, quiet)
    expect(some.message).toBe('Moved 1 item to trash')
    expect([some.kept, some.refused]).toEqual([null, null])
    const none = planCompletionToasts({ ...trash, filesProcessed: 0, topLevelSkipped: stayed }, quiet)
    expect([none.message, none.kept]).toEqual([null, null])
  })

  it('says the archive is why when it wasn’t found as it was made', () => {
    const plan = planCompletionToasts(
      {
        operationType: 'delete',
        filesProcessed: 0,
        filesSkipped: 0,
        appearedDuringMove: { ...kept, unprovenCount: 2, archiveUnconfirmed: true },
      },
      quiet,
    )
    expect(plan.message).toBeNull()
    expect(plan.kept).toBe(
      'The originals stayed where they were: Cmdr couldn’t confirm the archive is safely on the disk.',
    )
  })

  it('still says it over a kept-open done state and with done toasts off', () => {
    const plan = planCompletionToasts(
      {
        operationType: 'delete',
        filesProcessed: 5,
        filesSkipped: 0,
        appearedDuringMove: { ...kept, unprovenCount: 3 },
      },
      { keptOpen: true, doneToasts: false },
    )
    expect(plan.message).toBeNull()
    expect(plan.kept).toBe(
      '3 items stay where they are, in “Work”: Cmdr couldn’t tell whether they changed during the move.',
    )
  })

  it('says which stayed because the archive has no place for their tags', () => {
    const keptWith = (appearedDuringMove: Partial<typeof kept>) =>
      planCompletionToasts(
        {
          operationType: 'delete',
          filesProcessed: 5,
          filesSkipped: 0,
          appearedDuringMove: { ...kept, ...appearedDuringMove },
        },
        quiet,
      ).kept
    expect(keptWith({ notHeldCount: 1 })).toBe(
      '1 item stays where it is, in “Work”: the archive doesn’t hold its tags or other attributes.',
    )
    const back = withPlatform('windows')
    expect(keptWith({ notHeldCount: 1 })).toBe(
      '1 item stays where it is, in “Work”: the archive doesn’t hold its extra data from other apps (alternate data streams) or other attributes.',
    )
    back()
    expect(keptWith({ changedCount: 1, notHeldCount: 2, folderCount: 2 })).toBe(
      '1 item changed during the move and stays where it is, in “Work” and other source folders. 2 items stay where they are, in “Work” and other source folders: the archive doesn’t hold their tags or other attributes.',
    )
  })

  it('adds nothing to a delete that took everything', () => {
    const plan = planCompletionToasts({ operationType: 'delete', filesProcessed: 5, filesSkipped: 0 }, quiet)
    expect(plan.kept).toBeNull()
  })
})
