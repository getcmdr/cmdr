import { describe, it, expect } from 'vitest'
import type { SkipReasonCount, WriteCompleteEvent } from '#lib/ipc/bindings.js'
import { canceledMessage, canceledTitle, doneFigures, doneSkippedLines, doneTitle } from './transfer-done-summary'

function event(over: Partial<WriteCompleteEvent> = {}): WriteCompleteEvent {
  return {
    operationId: 'op-1',
    operationType: 'copy',
    filesProcessed: 1_240,
    filesSkipped: 6,
    bytesProcessed: 50_000_000,
    ...over,
  }
}

describe('doneTitle', () => {
  it('counts what the operation did, not what it skipped, with grouping', () => {
    expect(doneTitle('copy', event())).toBe('Copied 1,234 files')
    expect(doneTitle('move', event({ filesProcessed: 1, filesSkipped: 0 }))).toBe('Moved 1 file')
    expect(doneTitle('trash', event({ filesProcessed: 3, filesSkipped: 0 }))).toBe('Moved 3 files to the trash')
    expect(doneTitle('delete', event({ filesProcessed: 2, filesSkipped: 0 }))).toBe('Deleted 2 files')
  })

  it('says so when everything was skipped', () => {
    expect(doneTitle('copy', event({ filesProcessed: 4, filesSkipped: 4 }))).toBe('Nothing copied')
  })

  it('counts the items a Change attributes run changed, folders included', () => {
    const done = event({ operationType: 'attributes', filesProcessed: 5, filesSkipped: 2, bytesProcessed: 0 })
    expect(doneTitle('attributes', done)).toBe('Changed the attributes of 3 items')
  })
})

describe('canceledMessage', () => {
  it('says how many files a stopped delete took, which can’t come back', () => {
    const said = (filesProcessed: number) => canceledMessage({ operationType: 'delete', filesProcessed })
    expect(said(0)).toBe('You’ve canceled this delete. No files were deleted.')
    expect(said(1)).toBe('You’ve canceled this delete. 1 file is already gone, and the rest are still there.')
    expect(said(1_234)).toBe('You’ve canceled this delete. 1,234 files are already gone, and the rest are still there.')
  })

  it('says nothing of what’s gone and what’s still there when the server never answered for some of a delete', () => {
    const said = (filesProcessed: number, deletesUnanswered: number) =>
      canceledMessage({ operationType: 'delete', filesProcessed, deletesUnanswered })
    expect(said(0, 16)).toBe('You’ve canceled this operation.')
    expect(said(1_234, 1)).toBe('You’ve canceled this operation.')
    expect(said(1, 0)).toBe('You’ve canceled this delete. 1 file is already gone, and the rest are still there.')
  })

  it('says how many items a stopped move took, which stay in their new place', () => {
    const said = (filesProcessed: number) => canceledMessage({ operationType: 'move', filesProcessed })
    expect(said(0)).toBe('You’ve canceled this move. Nothing was moved.')
    expect(said(1)).toBe(
      'You’ve canceled this move. 1 item is already in its new place, and the rest are where they were.',
    )
    expect(said(1_234)).toBe(
      'You’ve canceled this move. 1,234 items are already in their new place, and the rest are where they were.',
    )
  })

  it('says that pasting again moves the rest only while the clipboard holds it', () => {
    const event = { operationType: 'move', filesProcessed: 39 } as const
    expect(canceledMessage(event, { restIsCut: true })).toBe(
      'You’ve canceled this move. 39 items are already in their new place, and the rest are where they were. Paste again to move the rest.',
    )
    expect(canceledMessage(event)).not.toContain('Paste again')
  })

  it('says that originals are still in place when a move stopped while clearing them, which “the rest” would hide', () => {
    const originalsStillInPlace = { count: 3_000, files: null }
    expect(canceledMessage({ operationType: 'move', filesProcessed: 3_000, originalsStillInPlace })).toBe(
      'Cmdr stopped before all the originals were gone. Everything it moved is at the destination and stays there. 3,000 originals are still in place, in whole or in part.',
    )
  })

  it('counts files where the backend did, the moved ones as the operation log does', () => {
    const said = (moved: number, left: number) =>
      canceledMessage({
        operationType: 'move',
        filesProcessed: moved,
        originalsStillInPlace: { count: 1, files: { moved, left } },
      })
    expect(said(30, 1_270)).toBe(
      'Cmdr moved 30 files, then stopped. 1,270 files are still in their old place. Copies that already reached the destination stay there.',
    )
    expect(said(1, 1)).toBe(
      'Cmdr moved 1 file, then stopped. 1 file is still in its old place. Copies that already reached the destination stay there.',
    )
    expect(said(0, 300)).toBe(
      'Cmdr stopped before any file was moved. 300 files are still in their old place. Copies that already reached the destination stay there.',
    )
  })

  it('says how many files a stopped copy had copied, which stay', () => {
    const said = (filesProcessed: number) => canceledMessage({ operationType: 'copy', filesProcessed })
    expect(said(0)).toBe('You’ve canceled this copy. No files were copied.')
    expect(said(1)).toBe('You’ve canceled this copy. 1 file is already copied and stays where it is.')
    expect(said(1_234)).toBe('You’ve canceled this copy. 1,234 files are already copied and stay where they are.')
  })

  it('counts only what came on top when the rest of a stopped copy was canceled, since files are there already', () => {
    const said = (filesProcessed: number) => canceledMessage({ operationType: 'copy', filesProcessed, goesOn: true })
    expect(said(0)).toBe(
      'Cmdr stopped before any more files were copied. What’s already at the destination stays there.',
    )
    expect(said(1)).toBe('Cmdr copied 1 more file, then stopped. What’s already at the destination stays there.')
    expect(said(1_234)).toBe(
      'Cmdr copied 1,234 more files, then stopped. What’s already at the destination stays there.',
    )
  })

  it('does the same for the rest of a stopped move', () => {
    const said = (moved: number) =>
      canceledMessage({
        operationType: 'move',
        filesProcessed: moved,
        originalsStillInPlace: { count: 1, files: { moved, left: 827 } },
        goesOn: true,
      })
    expect(said(0)).toBe(
      'Cmdr stopped before any more files were moved. 827 files are still in their old place. Copies that already reached the destination stay there.',
    )
    expect(said(12)).toBe(
      'Cmdr moved 12 more files, then stopped. 827 files are still in their old place. Copies that already reached the destination stay there.',
    )
  })

  it('calls a stopped extract an extract, though the backend ran it as a copy', () => {
    const stopped = (filesProcessed: number) => ({ operationType: 'copy' as const, filesProcessed })
    expect(canceledTitle(stopped(1), { extracted: true })).toBe('Extract canceled')
    expect(canceledTitle(stopped(1))).toBe('Copy canceled')
    const said = (filesProcessed: number) => canceledMessage(stopped(filesProcessed), { extracted: true })
    expect(said(0)).toBe('You’ve canceled this extract. No files were extracted.')
    expect(said(1)).toBe('You’ve canceled this extract. 1 file is already extracted and stays where it is.')
    expect(said(1_234)).toBe('You’ve canceled this extract. 1,234 files are already extracted and stay where they are.')
  })

  it('says how many items a stopped trash took', () => {
    const said = (filesProcessed: number) => canceledMessage({ operationType: 'trash', filesProcessed })
    expect(said(0)).toBe('You’ve canceled this move to trash. Nothing was moved.')
    expect(said(1)).toBe(
      'You’ve canceled this move to trash. 1 item is already in the trash, and the rest are where they were.',
    )
    expect(said(1_234)).toBe(
      'You’ve canceled this move to trash. 1,234 items are already in the trash, and the rest are where they were.',
    )
  })

  it('leaves the others without a count', () => {
    expect(canceledMessage({ operationType: 'compress', filesProcessed: 3 })).toBe('You’ve canceled this compression.')
  })
})

it('names what was gone before a delete started, never as already there', () => {
  const done = event({
    operationType: 'delete',
    filesProcessed: 3,
    filesSkipped: 2,
    skipReasons: [
      { reason: 'sourceGone', count: 1 },
      { reason: 'originalKept', count: 1 },
    ],
  })
  expect(doneTitle('delete', done)).toBe('Deleted 1 file')
  expect(doneSkippedLines(done)).toEqual(['1 item was gone by the time this started.'])
})

it('says that Locked items stayed, and that others weren’t finished', () => {
  const done = event({
    operationType: 'move',
    filesProcessed: 6,
    filesSkipped: 4,
    lockedKept: { skipped: 2, systemLocked: 1 },
    skipReasons: [
      { reason: 'locked', count: 3 },
      { reason: 'failed', count: 1 },
    ],
  })
  expect(doneSkippedLines(done)).toEqual([
    '2 locked items stayed where they were.',
    '1 item is locked by macOS, so it stayed where it was.',
    'Cmdr couldn’t finish 1 item.',
  ])
})

it('names what an agent’s copy left out, never as already there', () => {
  const done = event({
    filesProcessed: 5,
    filesSkipped: 3,
    skipReasons: [
      { reason: 'protected', count: 2 },
      { reason: 'linkNotFollowed', count: 1 },
    ],
  })
  expect(doneSkippedLines(done)).toEqual([
    'Skipped 2 items that are kept from agents.',
    'Skipped 1 symbolic link that an agent can’t follow.',
  ])
})

it('counts the folders of a delete that only took empty ones', () => {
  const done = event({ operationType: 'delete', filesProcessed: 1, filesSkipped: 1, foldersRemoved: 2 })
  expect(doneTitle('delete', done)).toBe('Delete complete: 2 empty folders')
})

it('says what left before a compress got its turn', () => {
  const skipReasons: SkipReasonCount[] = [{ reason: 'sourceGone', count: 1 }]
  const done = event({ operationType: 'compress', filesProcessed: 3, filesSkipped: 1, skipReasons })
  expect(doneSkippedLines(done)).toEqual(['1 item was gone by the time this started.'])
})

describe('a compress that left items out', () => {
  const done = event({
    operationType: 'compress',
    filesProcessed: 4,
    filesSkipped: 2,
    leftOut: { itemCount: 2, names: ['latest', 'pipe'], reason: 'linksAndSpecialFiles' },
  })

  it('counts what it packed, without what it left out', () => {
    expect(doneTitle('compress', done)).toBe('Compressed 2 files')
  })

  it('names what the archive is missing, which never already existed', () => {
    expect(doneSkippedLines(done)).toEqual([
      '2 items aren’t in the archive: latest and pipe. Cmdr doesn’t put links or special files into archives.',
    ])
  })
})

it('a compress that asked about its archive says so under the title too', () => {
  const done = event({ operationType: 'compress', filesSkipped: 0, askedAboutArchive: { kind: 'madeAnyway' } })
  expect(doneSkippedLines(done)).toEqual(['Cmdr can’t open this archive, but other apps may.'])
})

it('a trash names the files and folders it took', () => {
  const done = event({ operationType: 'trash', filesProcessed: 2, filesSkipped: 0 })
  expect(doneTitle('trash', done, { fileCount: 1, folderCount: 1 })).toBe('Moved 1 file and 1 folder to trash')
})

describe('doneSkippedLines', () => {
  it('names why the skips happened', () => {
    expect(doneSkippedLines(event({ filesSkipped: 12 }))).toEqual(['Skipped 12 files that already existed'])
    expect(doneSkippedLines(event({ filesSkipped: 1 }))).toEqual(['Skipped 1 file that already existed'])
  })

  it('gives each reason a line, and calls only the rest files that already existed', () => {
    const skipReasons: SkipReasonCount[] = [
      { reason: 'noContent', count: 2 },
      { reason: 'nameRefused', count: 1 },
    ]
    expect(doneSkippedLines(event({ filesSkipped: 12, skipReasons }))).toEqual([
      'Skipped 9 files that already existed',
      'Skipped 1 item because of a name the destination can’t store.',
      'Skipped 2 items because of symbolic links or special files with no contents to copy.',
    ])
    expect(doneSkippedLines(event({ filesSkipped: 3, skipReasons }))).toHaveLength(2)
  })

  it('counts a synchronize run’s skips, never as files that already existed', () => {
    expect(doneSkippedLines(event({ operationType: 'sync', filesSkipped: 2 }))).toEqual(['2 skipped'])
  })

  it('says why a synchronize run skipped each, a line per reason', () => {
    const skipReasons: SkipReasonCount[] = [
      { reason: 'dirNotEmpty', count: 2 },
      { reason: 'drift', count: 1 },
    ]
    expect(doneSkippedLines(event({ operationType: 'sync', filesSkipped: 3, skipReasons }))).toEqual([
      '3 skipped',
      '1 item changed since the review.',
      '2 folders still hold items.',
    ])
  })

  it('says nothing about skips that didn’t happen', () => {
    expect(doneSkippedLines(event({ filesSkipped: 0 }))).toEqual([])
  })

  it('words a Change attributes run’s skips by reason, never as files that already existed', () => {
    const skips = {
      notOwner: 2,
      noAccess: 0,
      locked: 0,
      readOnlyVolume: 0,
      link: 1,
      otherDrive: 0,
      unreadable: 0,
      vanished: 0,
      notFullyApplied: 0,
      unavailable: 0,
      other: 0,
    }
    const done = event({ operationType: 'attributes', filesProcessed: 5, filesSkipped: 2, attributeSkips: skips })
    expect(doneSkippedLines(done)).toEqual([
      'You don’t own 2 of these, so they stayed as they were. Skipped 1 link: Cmdr never changes or follows a link.',
    ])
  })
})

describe('doneFigures', () => {
  it('gives size, time, and average speed when it knows all three', () => {
    expect(doneFigures(event({ bytesProcessed: 50_000_000 }), 10_000)).toEqual({
      kind: 'rate',
      bytes: 50_000_000,
      seconds: 10,
      bytesPerSecond: 5_000_000,
    })
  })

  it('gives the size alone when it doesn’t know how long it took, or under a second', () => {
    expect(doneFigures(event({ bytesProcessed: 900 }), null)).toEqual({ kind: 'size', bytes: 900 })
    expect(doneFigures(event({ bytesProcessed: 900 }), 400)).toEqual({ kind: 'size', bytes: 900 })
  })

  it('gives the time alone for an operation that moved no bytes', () => {
    expect(doneFigures(event({ bytesProcessed: 0 }), 4_000)).toEqual({ kind: 'time', seconds: 4 })
  })

  it('says nothing with neither', () => {
    expect(doneFigures(event({ bytesProcessed: 0 }), null)).toBeNull()
  })
})

describe('doneSkippedLines of "Copy the rest"', () => {
  it('says what the stopped job had brought is already there, apart from what was skipped', () => {
    expect(doneSkippedLines(event({ filesSkipped: 1_240, filesBroughtBefore: 1_240 }))).toEqual([
      '1,240 files were already there',
    ])
    expect(doneSkippedLines(event({ filesSkipped: 1, filesBroughtBefore: 1 }))).toEqual(['1 file was already there'])
    expect(doneSkippedLines(event({ filesSkipped: 9, filesBroughtBefore: 3 }))).toEqual([
      '3 files were already there',
      ...doneSkippedLines(event({ filesSkipped: 6 })),
    ])
  })
})

describe('doneSkippedLines of "Move the rest"', () => {
  it('never sounds like one file told twice beside a skip', () => {
    const move = event({ operationType: 'move', filesProcessed: 6, filesSkipped: 2, filesBroughtBefore: 1 })
    expect(doneSkippedLines(move)).toEqual([
      '1 file that arrived before the move stopped is still in both places',
      'Skipped 1 file that already existed',
    ])
  })

  it('says that the originals of what was already there are still in their folder too', () => {
    const moved = event({ operationType: 'move', filesSkipped: 341, filesBroughtBefore: 341 })
    expect(doneSkippedLines(moved)).toEqual(['341 files that arrived before the move stopped are still in both places'])
  })
})

describe('doneSkippedLines of a copy of only some files (#707)', () => {
  it('says what the filter left out on a line of its own, apart from the skips', () => {
    expect(doneSkippedLines(event({ leftOutByFilter: 88 }))).toEqual([
      ...doneSkippedLines(event()),
      'Your filter left out 88 files.',
    ])
    expect(doneSkippedLines(event({ filesSkipped: 0, leftOutByFilter: 1 }))).toEqual(['Your filter left out 1 file.'])
    expect(doneSkippedLines(event({ filesSkipped: 0, leftOutByFilter: 0 }))).toEqual([])
  })
})
