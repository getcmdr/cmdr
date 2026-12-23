import { describe, it, expect } from 'vitest'
import type { WriteCompleteEvent } from '#lib/ipc/bindings.js'
import { doneFigures, doneSkippedLine, doneTitle } from './transfer-done-summary'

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

describe('a compress that left items out', () => {
  const done = event({
    operationType: 'compress',
    filesProcessed: 2,
    filesSkipped: 2,
    leftOut: { itemCount: 2, names: ['latest', 'pipe'], reason: 'linksAndSpecialFiles' },
  })

  it('counts what it packed, never less for what it left out', () => {
    expect(doneTitle('compress', done)).toBe('Compressed 2 files')
  })

  it('names what the archive is missing, which never already existed', () => {
    expect(doneSkippedLine(done)).toBe(
      '2 items aren’t in the archive: latest and pipe. Cmdr doesn’t put links or special files into archives.',
    )
  })
})

it('a trash names the files and folders it took', () => {
  const done = event({ operationType: 'trash', filesProcessed: 2, filesSkipped: 0 })
  expect(doneTitle('trash', done, { fileCount: 1, folderCount: 1 })).toBe('Moved 1 file and 1 folder to trash')
})

describe('doneSkippedLine', () => {
  it('names why the skips happened', () => {
    expect(doneSkippedLine(event({ filesSkipped: 12 }))).toBe('Skipped 12 files that already existed')
    expect(doneSkippedLine(event({ filesSkipped: 1 }))).toBe('Skipped 1 file that already existed')
  })

  it('counts a synchronize run’s skips, never as files that already existed', () => {
    expect(doneSkippedLine(event({ operationType: 'sync', filesSkipped: 2 }))).toBe('2 skipped')
  })

  it('says nothing about skips that didn’t happen', () => {
    expect(doneSkippedLine(event({ filesSkipped: 0 }))).toBeNull()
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
    expect(doneSkippedLine(done)).toBe(
      'You don’t own 2 of these, so they stayed as they were. Skipped 1 link: Cmdr never changes or follows a link.',
    )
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
