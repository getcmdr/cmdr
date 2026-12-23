import { describe, expect, it } from 'vitest'
import { getUserFriendlyMessage } from './transfer-error-messages'
import type { WriteOperationError } from '#lib/file-explorer/types.js'

describe('the words for each operation', () => {
  /** A key with no entry renders as itself, so a synchronize run's error dialog was titled
   *  "errors.write.ioError.title.sync" (hands-on test of batch 2, 2026-12-23). */
  it.each(['compress', 'sync', 'attributes', 'tag', 'archive_edit', 'copy', 'move', 'delete', 'trash'] as const)(
    'has words for every plain error of a %s operation',
    (operationType) => {
      const path = '/test_user_1/a.txt'
      const errors = [
        { type: 'source_not_found', path },
        { type: 'destination_not_found', path },
        { type: 'destination_inside_source', source: path, destination: path },
        { type: 'cancelled', message: '' },
        { type: 'read_error', path, message: '' },
        { type: 'write_error', path, message: '' },
        { type: 'io_error', path, message: '' },
        { type: 'permission_denied', path, message: '', refusal: 'other', refusedFolder: null, side: null },
        { type: 'device_disconnected', path, side: null },
        { type: 'a_type_from_a_newer_backend', path },
      ] as unknown as WriteOperationError[]
      // A destination is a copy's or a move's to miss: a delete never reaches these two.
      const reachable = errors.filter(
        ({ type }) =>
          !['delete', 'trash'].includes(operationType) ||
          !['destination_not_found', 'destination_inside_source'].includes(type),
      )
      for (const error of reachable) {
        const { title, message, suggestion } = getUserFriendlyMessage(error, operationType)
        for (const text of [title, message, suggestion]) {
          expect(text, error.type).not.toMatch(/errors\.write/)
          expect(text, error.type).not.toBe('')
        }
      }
    },
  )

  /** A compress or a synchronize run that can't READ a file never changed anything there, and its
   *  destination is fine. */
  it('never sends someone to the destination over a file that couldn’t be read', () => {
    const error: WriteOperationError = {
      type: 'permission_denied',
      path: '/test_user_1/a.txt',
      message: '',
      errno: null,
      refusal: 'unclassified',
      refusedFolder: null,
      side: 'source',
    }
    for (const operationType of ['compress', 'sync'] as const) {
      const { message, suggestion } = getUserFriendlyMessage(error, operationType)
      expect(message).toBe('You don’t have permission to do this here.')
      expect(suggestion).toBe('Check that you have access to this item and to the folder it’s in.')
    }
  })

  it('titles an error by the operation it stopped', () => {
    const error: WriteOperationError = { type: 'io_error', path: '/p', message: '' }
    expect(getUserFriendlyMessage(error, 'sync').title).toBe('Couldn’t finish synchronizing')
    expect(getUserFriendlyMessage(error, 'archive_edit').title).toBe('Couldn’t finish editing the archive')
    expect(getUserFriendlyMessage(error, 'copy').title).toBe('Couldn’t copy')
  })
})
