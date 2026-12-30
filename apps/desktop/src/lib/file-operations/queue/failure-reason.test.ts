/**
 * The failed row's reason, mapped from the wire snapshot onto the error
 * pipeline. The pipeline itself is covered in
 * `../transfer/transfer-error-messages.test.ts`; these tests are about the
 * mapping, which is the part a new operation type can silently break.
 */

import { describe, it, expect } from 'vitest'
import type { OperationSnapshot, WriteOperationError } from '#lib/ipc/bindings.js'
import { FOUR, tally } from '../partly-done/test-left-behind'
import { failureIncidentFor, failureReasonFor } from './failure-reason'

function snapshot(error: WriteOperationError | null, over: Partial<OperationSnapshot> = {}): OperationSnapshot {
  return {
    operationId: 'op-1',
    operationType: 'copy',
    status: error === null ? 'running' : 'failed',
    source: '/Users/me/Documents/report.pdf',
    destination: '/Volumes/Backup',
    rollbackSupport: 'settled',
    reverses: null,
    error,
    notTransferred: null,
    canRetry: false,
    conflictPolicy: null,
    startedAt: null,
    items: null,
    ...over,
  }
}

describe('failureReasonFor', () => {
  it('says nothing about a row that carries no error', () => {
    expect(failureReasonFor(snapshot(null))).toBeNull()
  })

  it('doesn’t say the originals are untouched for a move whose folder went midway', () => {
    const error: WriteOperationError = { type: 'destination_not_found', path: '/Volumes/Backup' }
    const over = { operationType: 'move', notTransferred: { ...FOUR, tally: tally({ done: 310 }) } } as const
    expect(failureReasonFor(snapshot(error, { operationType: 'move' }))?.message).toContain('untouched')
    const midway = failureReasonFor(snapshot(error, over))
    expect(midway?.message).toMatch(/^It may have been renamed or removed/)
    expect(midway?.suggestion).toBe('Put the folder back where it was, then retry.')
  })

  it('picks the per-operation wording from the operation type', () => {
    const error: WriteOperationError = {
      type: 'permission_denied',
      path: '/protected',
      message: 'nope',
      errno: null,
      refusal: 'unclassified',
      refusedFolder: null,
      side: null,
    }

    const copying = failureReasonFor(snapshot(error))
    const deleting = failureReasonFor(snapshot(error, { operationType: 'delete' }))

    expect(copying?.message).toBe('You don’t have permission to copy files here.')
    expect(deleting?.message).toBe('You don’t have permission to delete files here.')
  })

  it('carries the variant’s own facts, not a generic sentence', () => {
    const error: WriteOperationError = {
      type: 'insufficient_space',
      required: 1_000_000_000,
      available: 500_000_000,
      volumeName: 'Backup',
    }
    const reason = failureReasonFor(snapshot(error))
    expect(reason?.title).toBe('The destination may not have enough space')
    expect(reason?.message).toContain('1.00 GB')
    expect(reason?.message).toContain('500.00 MB')
  })

  it('borrows the copy wording for the operation types the catalog has no arm for', () => {
    // `archive_edit`, `rename`, `create_folder`, and `create_file` reach the
    // queue as wire types the `errors.write.*` catalog never phrases; falling
    // back keeps them readable instead of resolving a missing key.
    const error: WriteOperationError = { type: 'source_not_found', path: '/gone.zip' }
    for (const operationType of ['archive_edit', 'rename', 'create_folder', 'create_file'] as const) {
      expect(failureReasonFor(snapshot(error, { operationType }))?.message).toBe(
        'The file or folder you tried to copy no longer exists.',
      )
    }
  })
})

describe('failureIncidentFor', () => {
  it('names no item, whatever stopped the delete', () => {
    const path = '/work/private.txt'
    const errors: WriteOperationError[] = [
      { type: 'file_locked', path },
      {
        type: 'permission_denied',
        path,
        message: 'nope',
        errno: 1,
        refusal: 'unclassified',
        refusedFolder: null,
        side: null,
      },
      {
        type: 'folders_not_writable',
        path,
        itemCount: 1,
        ownedByAnotherUser: 0,
        readOnly: 1,
        locked: 0,
        named: [{ path, block: 'readOnly', lock: null }],
      },
    ]
    for (const error of errors) {
      const failed = snapshot(error, { operationType: 'delete' })
      expect(failureReasonFor(failed)?.title).toBe('Can’t delete “private.txt”')
      const title = failureIncidentFor(failed, 'queueFailure')?.title
      expect(title, error.type).toBeTruthy()
      expect(title, error.type).not.toContain('private')
    }
  })
})
