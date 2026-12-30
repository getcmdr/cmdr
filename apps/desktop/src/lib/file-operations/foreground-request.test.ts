/**
 * Resolving a Show request against the MAIN window's own snapshot: the id
 * crosses the window boundary, and everything the dialog renders comes from what
 * this window knows about that operation.
 */

import { beforeEach, describe, it, expect, vi } from 'vitest'
import { FOUR, keptRow, tally } from './partly-done/test-left-behind'
import { showStartedRetry } from './partly-done/started-retries'
import { adoptedOperationFor, operationToShow } from './foreground-request'
import type { OperationRow } from './queue/operations-store.svelte'
import type { OperationSnapshot } from '#lib/ipc/bindings.js'

const getKeptOperation = vi.hoisted(() => vi.fn<(id: string) => Promise<OperationSnapshot | null>>())
vi.mock('#lib/tauri-commands/index.js', () => ({
  getKeptOperation,
  requestForegroundOperation: () => Promise.resolve(),
}))

function row(operationId: string, operationType: OperationSnapshot['operationType'] = 'copy'): OperationRow {
  return {
    snapshot: {
      operationId,
      operationType,
      status: 'running',
      source: '/Volumes/Card/DCIM',
      destination: '/Users/me/import',
      rollbackSupport: 'supported',
      reverses: null,
      error: null,
      notTransferred: null,
      canRetry: false,
      conflictPolicy: null,
      startedAt: null,
      items: null,
    },
    progress: null,
  }
}

describe('adoptedOperationFor', () => {
  it('takes along what an edit of a zip does, for the title', () => {
    const edit = row('op-1', 'archive_edit')
    edit.snapshot.items = { count: 1, kinds: null, names: ['a'], from: '~/big.zip', to: null, zipEdit: 'delete' }

    expect(adoptedOperationFor([edit], 'op-1')?.zipEdit).toBe('delete')
  })

  it('says that a copy is an extract, which an agent may have started', () => {
    const extract = row('op-1')
    extract.snapshot.items = {
      count: 1,
      kinds: null,
      names: ['a'],
      from: '~',
      to: '~/b',
      zipEdit: null,
      extracts: true,
    }

    expect(adoptedOperationFor([extract], 'op-1')?.extracts).toBe(true)
    expect(adoptedOperationFor([row('op-2')], 'op-2')?.extracts).toBeUndefined()
  })

  it('describes the operation the id names, and nothing more', () => {
    const rows = [row('op-1'), row('op-2', 'move')]

    expect(adoptedOperationFor(rows, 'op-2')).toEqual({
      operationId: 'op-2',
      operationType: 'move',
      sourcePath: '/Volumes/Card/DCIM',
      destinationPath: '/Users/me/import',
      reverses: null,
      zipEdit: null,
    })
  })

  it('carries the reversal fact through, so the dialog can title itself honestly', () => {
    // Undoing a move runs AS a move. Drop `reverses` here and the adopted dialog
    // titles itself "Moving...", naming the thing the person asked to undo.
    const reversal = row('op-3', 'move')
    reversal.snapshot.reverses = 'move'

    expect(adoptedOperationFor([reversal], 'op-3')?.reverses).toBe('move')
  })

  it('calls a server’s top folder by the server’s name, whose path is “/”', () => {
    const copy = row('op-4')
    copy.snapshot.destination = '/'
    copy.snapshot.items = { count: 1, kinds: null, names: ['a'], from: '~/photos', to: 'testnas', zipEdit: null }

    expect(adoptedOperationFor([copy], 'op-4')?.names).toEqual({ source: 'photos', destination: 'testnas' })
  })

  it('has nothing for an operation this window no longer lists', () => {
    // Ordinary, not defensive: an operation that ended between the click and the
    // delivery has left the snapshot, and its queue row went with it.
    expect(adoptedOperationFor([row('op-1')], 'op-gone')).toBeNull()
  })

  it('has nothing for an instant operation, which shows no progress at all', () => {
    expect(adoptedOperationFor([row('op-1', 'rename')], 'op-1')).toBeNull()
    expect(adoptedOperationFor([row('op-1', 'create_folder')], 'op-1')).toBeNull()
    expect(adoptedOperationFor([row('op-1', 'create_file')], 'op-1')).toBeNull()
  })
})

describe('operationToShow', () => {
  beforeEach(() => getKeptOperation.mockReset())

  it('asks for the list of a job that left files behind, since its row has only the numbers', async () => {
    getKeptOperation.mockResolvedValue(keptRow({ notTransferred: { ...FOUR, tally: tally() } }))
    const shown = await operationToShow([{ snapshot: keptRow(), progress: null }], 'op-1')
    expect(shown?.kept?.event.notTransferred?.items).toHaveLength(4)
    expect(shown?.kept?.event).toMatchObject({ filesProcessed: 700, filesSkipped: 4 })
  })

  it('shows nothing for one dismissed meanwhile', async () => {
    getKeptOperation.mockResolvedValue(null)
    expect(await operationToShow([{ snapshot: keptRow(), progress: null }], 'op-1')).toBeNull()
  })

  it('watches a running one without asking', async () => {
    expect((await operationToShow([row('op-1')], 'op-1'))?.kept).toBeUndefined()
    expect(getKeptOperation).not.toHaveBeenCalled()
  })

  it('knows a Retry this window started before any row of it got here, once', async () => {
    const retry = {
      operationId: 'op-2',
      operationType: 'copy' as const,
      sourcePath: '/a',
      destinationPath: '/b',
      reverses: null,
      zipEdit: null,
      retryOf: { total: 700, done: 696 },
    }
    showStartedRetry(retry)
    expect(await operationToShow([], 'op-2')).toEqual(retry)
    expect(await operationToShow([], 'op-2')).toBeNull()
  })
})
