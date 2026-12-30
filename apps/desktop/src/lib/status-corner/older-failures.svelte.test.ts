/**
 * Once a newer job ends well, the corner is done with the failures from before it: "Couldn't finish"
 * right after a good copy read as if that copy had stopped.
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import type { OperationSnapshot, WriteCompleteEvent } from '#lib/ipc/bindings.js'
import type { OperationRow } from '#lib/file-operations/queue/operations-store.svelte.js'

const live = vi.hoisted(() => ({
  complete: null as ((event: WriteCompleteEvent) => void) | null,
  unlisten: vi.fn(),
}))
vi.mock('#lib/tauri-commands/index.js', () => ({
  listOperations: vi.fn(() => Promise.resolve([])),
  onOperationsChanged: vi.fn(() => Promise.resolve(() => {})),
  onWriteProgress: vi.fn(() => Promise.resolve(() => {})),
  onWriteComplete: vi.fn((handler: (event: WriteCompleteEvent) => void) => {
    live.complete = handler
    return Promise.resolve(live.unlisten)
  }),
}))

let rows: OperationRow[] = []
vi.mock('#lib/file-operations/queue/main-window-operations.svelte.js', () => ({
  getMainWindowOperationRows: () => rows,
}))

import { pickChipState } from './operation-chip'
import {
  getOlderFailures,
  noteOperations,
  startOlderFailuresWatch,
  stopOlderFailuresWatch,
} from './older-failures.svelte'

type Type = OperationSnapshot['operationType']

function row(operationId: string, status: OperationSnapshot['status'], operationType: Type = 'copy'): OperationRow {
  return {
    snapshot: {
      operationId,
      operationType,
      status,
      source: '/src',
      destination: '/dst',
      rollbackSupport: 'supported',
      reverses: null,
      error: status === 'failed' ? { type: 'source_not_found', path: '/src/a' } : null,
      canRetry: false,
      conflictPolicy: null,
      startedAt: null,
      notTransferred: null,
      items: null,
    },
    progress: null,
  }
}

/** One `operations-changed`. */
function show(...next: OperationRow[]): void {
  rows = next
  noteOperations(rows)
}

function endWell(operationId: string, operationType: Type = 'copy'): void {
  live.complete?.({ operationId, operationType } as WriteCompleteEvent)
}

/** What the corner says about the rows as they stand. */
function corner() {
  return pickChipState(rows, null, null, getOlderFailures())
}

beforeEach(async () => {
  rows = []
  await startOlderFailuresWatch()
})

afterEach(() => {
  stopOlderFailuresWatch()
})

describe('an older failure in the corner', () => {
  it('doesn’t come back after a newer job ended well', () => {
    show(row('old', 'running'))
    show(row('old', 'failed'))
    expect(corner()).toEqual({ kind: 'failure', count: 1 })

    show(row('new', 'running'), row('old', 'failed'))
    endWell('new')
    show(row('old', 'failed'))

    expect(corner()).toBeNull()
  })

  it('is over too when the newer job was too quick to be listed', () => {
    show(row('old', 'failed'))
    endWell('blink')
    expect(corner()).toBeNull()
  })

  it('stays after a newer job that didn’t end well', () => {
    show(row('old', 'failed'))
    show(row('new', 'running'), row('old', 'failed'))
    // Canceled: the row goes, and no `write-complete` comes.
    show(row('old', 'failed'))
    expect(corner()).toEqual({ kind: 'failure', count: 1 })
  })

  it('counts only what failed since', () => {
    show(row('old', 'failed'))
    endWell('good')
    show(row('later', 'running'), row('old', 'failed'))
    show(row('old', 'failed'), row('later', 'failed'))
    expect(corner()).toEqual({ kind: 'failure', count: 1 })
  })
})

describe('a failure that is news', () => {
  it('stays when an OLDER job ends well: the corner never got to show it', () => {
    show(row('long', 'running'))
    show(row('long', 'running'), row('short', 'running'))
    show(row('long', 'running'), row('short', 'failed'))
    endWell('long')
    show(row('short', 'failed'))
    expect(corner()).toEqual({ kind: 'failure', count: 1 })
  })

  it('stays when its job stops after the newer one ended', () => {
    show(row('first', 'running'))
    show(row('first', 'running'), row('second', 'running'))
    endWell('second')
    show(row('first', 'failed'))
    expect(corner()).toEqual({ kind: 'failure', count: 1 })
  })

  it.each<[string, Type]>([
    ['a rename', 'rename'],
    ['a save of an edited server file', 'edit'],
  ])('stays after %s, which the corner never speaks of', (_what, operationType) => {
    show(row('old', 'failed'))
    show(row('small', 'running', operationType), row('old', 'failed'))
    endWell('small', operationType)
    expect(corner()).toEqual({ kind: 'failure', count: 1 })
  })
})

describe('the watch', () => {
  it('forgets a failure that left the queue, and drops its listener on stop', () => {
    show(row('old', 'failed'))
    endWell('new')
    expect(getOlderFailures().size).toBe(1)
    show()
    expect(getOlderFailures().size).toBe(0)

    stopOlderFailuresWatch()
    expect(live.unlisten).toHaveBeenCalled()
  })
})
