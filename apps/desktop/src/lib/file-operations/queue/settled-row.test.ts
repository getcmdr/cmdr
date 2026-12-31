/** What a stopped row offers after a missing right (#261): the rest of it, or nothing. */

import { describe, expect, it } from 'vitest'
import type { OperationSnapshot, TransferTally, WriteOperationError } from '#lib/ipc/bindings.js'
import { keptRow, tally } from '../partly-done/test-left-behind'
import { failureReasonFor } from './failure-reason'
import { offersRowRetry, rowRetryKey, settledTitle } from './settled-row'

const denied: WriteOperationError = {
  type: 'permission_denied',
  path: '/card/photos/closed/a.raw',
  message: 'no',
  errno: 13,
  refusal: 'unclassified',
  refusedFolder: null,
  side: 'source',
}
const stayed: WriteOperationError = {
  type: 'source_not_removed',
  path: '/card/photos/closed/a.raw',
  landedAt: '/disk/backup/a.raw',
  cause: denied,
}

/** The hands-on test: half of it moved, the other half in both places. */
const HALF = tally({ total: 60, done: 30, inBothPlaces: 30, notTransferred: 0 })

function row(error: WriteOperationError, numbers: TransferTally | null, over: Partial<OperationSnapshot> = {}) {
  const list = keptRow().notTransferred
  return keptRow({
    status: 'failed',
    operationType: 'move',
    error,
    notTransferred: list && { ...list, files: 0, tally: numbers },
    ...over,
  })
}

describe('the title of a stopped move', () => {
  it('says how many are in both places beside how many moved', () => {
    const numbers = tally({ total: 1_000, done: 333, inBothPlaces: 334, notReached: 333, notTransferred: 0 })
    expect(settledTitle(row(denied, numbers))).toBe('Moved 333 of 1,000 files, 334 in both places')
  })

  it('counts the ones that an earlier run had brought, whose originals are there still', () => {
    const numbers = tally({ total: 667, done: 333, broughtBefore: 334, notTransferred: 0 })
    expect(settledTitle(row(denied, numbers))).toBe('Moved 333 of 667 files, 334 in both places')
  })

  it('says nothing of it for a copy, or where none is', () => {
    const none = tally({ total: 10, done: 4, notReached: 6, notTransferred: 0 })
    expect(settledTitle(row(denied, none))).toBe('Moved 4 of 10 files')
    const copy = tally({ total: 10, done: 4, broughtBefore: 3, notReached: 3, notTransferred: 0 })
    expect(settledTitle(row(denied, copy, { operationType: 'copy' }))).toBe('Copied 4 of 10 files')
  })
})

describe('an extract that a full disk stopped', () => {
  it('says "Retry", since it starts over in a new folder', () => {
    const full: WriteOperationError = { type: 'destination_full', path: '/disk/backup' }
    const numbers = tally({ total: 60, done: 30, notReached: 30, notTransferred: 0 })
    const copy = row(full, numbers, { operationType: 'copy' })
    expect(rowRetryKey(copy)).toBe('fileOperations.partlyDone.copyRest')
    const extract = { ...copy, items: { extracts: true } as OperationSnapshot['items'] }
    expect(offersRowRetry(extract)).toBe(true)
    expect(rowRetryKey(extract)).toBe('queue.row.retry')
  })
})

describe('a move that a missing right stopped', () => {
  it.each([
    ['the right itself', denied],
    ['an original that wouldn’t go', stayed],
    ['with new files kept', { type: 'new_files_kept', cause: denied, kept: [] } as unknown as WriteOperationError],
  ])('offers its rest after %s', (_, error) => {
    expect(offersRowRetry(row(error, HALF))).toBe(true)
    expect(rowRetryKey(row(error, HALF))).toBe('fileOperations.partlyDone.moveRest')
  })

  it('says "Move the rest" also when every file is in both places', () => {
    const all = row(denied, tally({ total: 30, done: 0, inBothPlaces: 30, notTransferred: 0 }))
    expect(offersRowRetry(all)).toBe(true)
    expect(rowRetryKey(all)).toBe('fileOperations.partlyDone.moveRest')
  })

  it('offers "Copy the rest" for a copy', () => {
    const copy = row(denied, tally({ total: 60, done: 30, notReached: 30, notTransferred: 0 }), {
      operationType: 'copy',
    })
    expect(offersRowRetry(copy)).toBe(true)
    expect(rowRetryKey(copy)).toBe('fileOperations.partlyDone.copyRest')
  })

  it.each([
    ['nothing went yet', tally({ total: 60, done: 0, notTransferred: 0, notReached: 60 })],
    ['nothing is left', tally({ total: 60, done: 60, notTransferred: 0 })],
    ['the rest was left out on purpose', tally({ total: 60, done: 50, skipped: 10, notTransferred: 0 })],
    ['nobody has its numbers', null],
  ])('offers nothing when %s', (_, numbers) => {
    expect(offersRowRetry(row(denied, numbers))).toBe(false)
  })

  it('offers it for a rest that stopped before it did anything, since the job had got somewhere before', () => {
    const rest = row(denied, tally({ total: 60, done: 0, notTransferred: 0, notReached: 60, goesOn: true }))
    expect(offersRowRetry(rest)).toBe(true)
    expect(rowRetryKey(rest)).toBe('fileOperations.partlyDone.moveRest')
  })

  it('offers nothing for an extract, whose second start lands in a folder of its own', () => {
    const extract = row(denied, tally({ total: 60, done: 30, notReached: 30, notTransferred: 0 }), {
      operationType: 'copy',
      items: { extracts: true } as OperationSnapshot['items'],
    })
    expect(offersRowRetry(extract)).toBe(false)
  })

  it('offers nothing where the backend doesn’t, or for a synchronize run', () => {
    expect(offersRowRetry(row(denied, HALF, { canRetry: false }))).toBe(false)
    expect(offersRowRetry(row(denied, HALF, { operationType: 'sync' }))).toBe(false)
  })

  it('offers nothing when it was no missing right, but a pulled drive', () => {
    const cause: WriteOperationError = { type: 'device_disconnected', path: '/disk', side: null }
    expect(offersRowRetry(row({ ...stayed, cause }, HALF))).toBe(false)
  })

  it('sends the person to the button, and never to delete the original themselves', () => {
    const said = failureReasonFor(row(stayed, HALF))?.suggestion ?? ''
    expect(said).toContain('Once you have access, “Move the rest” goes on from here.')
    expect(said).not.toContain('delete the original yourself')
    const without = failureReasonFor(row(stayed, HALF, { canRetry: false }))?.suggestion ?? ''
    expect(without).toContain('delete the original yourself')
    expect(without).not.toContain('Move the rest')
  })
})
