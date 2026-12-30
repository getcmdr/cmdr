/**
 * The open Operation log keeps its rows true: an operation that ends, or a rollback that
 * starts or ends anywhere, shows without closing and reopening the dialog. And where the
 * cursor starts, which needs the same journal: ⌘Z on the newest operation that can still be
 * rolled back, ⌥⌘L on the newest one.
 *
 * The backend is a double with the one promise the dialog builds on: the journal holds an
 * operation's ending BEFORE `operations-changed` stops listing it
 * (`crates/cmdr-operations/src/journal_before_queue_tests.rs`).
 */

import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from 'vitest'
import { flushSync, mount, tick, unmount } from 'svelte'
import type { OperationRow, OperationSnapshot, OperationTreeView } from '#lib/ipc/bindings.js'

const backend = vi.hoisted(() => ({
  journal: [] as OperationRow[],
  onChanged: null as ((event: { operations: OperationSnapshot[] }) => void) | null,
  stopped: 0,
  getOperationLogDetail: vi.fn<(opId: string) => Promise<unknown>>(),
  getRecentOperationLogEntries: vi.fn<(page: { limit: number; offset: number }) => Promise<OperationRow[]>>(),
  getOperationLogTree: vi.fn<(opId: string) => Promise<OperationTreeView | null>>(),
  rollbackOperation: vi.fn<() => Promise<{ inverseOpId: string }>>(),
}))

vi.mock('#lib/tauri-commands/index.js', () => ({
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
  trackEvent: vi.fn(() => Promise.resolve()),
  getRecentOperationLogEntries: (limit: number, offset: number) =>
    backend.getRecentOperationLogEntries({ limit, offset }),
  getOperationLogDetail: backend.getOperationLogDetail,
  rollbackOperation: backend.rollbackOperation,
  onOperationsChanged: (handler: typeof backend.onChanged) => {
    backend.onChanged = handler
    return Promise.resolve(() => {
      backend.stopped++
    })
  },
}))

vi.mock('#lib/tauri-commands/operation-log.js', () => ({
  getOperationLogTree: backend.getOperationLogTree,
  startOperationLogTreeBackfill: vi.fn(() => Promise.resolve({ kind: 'started' })),
  cancelOperationLogTreeBackfill: vi.fn(() => Promise.resolve()),
  onOperationLogTreeBackfill: vi.fn(() => Promise.resolve(() => {})),
  onOperationLogTreeIndexesSettled: vi.fn(() => Promise.resolve(() => {})),
}))

vi.mock('#lib/settings/reactive-settings.svelte.js', () => ({
  getFileSizeFormat: () => 'binary',
  formatDateTime: () => '2026-07-09 12:00',
  getOperationLogRecording: () => true,
}))

vi.mock('#lib/logging/logger.js', () => ({
  getAppLogger: () => ({ warn: vi.fn(), info: vi.fn(), debug: vi.fn(), error: vi.fn() }),
}))

import OperationLogDialog from './OperationLogDialog.svelte'
import {
  closeOperationLog,
  loadMoreOperations,
  markOperationRollingBack,
  openOperationLog,
  operationLogState,
  OPERATION_LOG_PAGE,
  ROLLBACK_LOOK_BACK,
} from './operation-log-trigger.svelte'
import { fileRow, treeView } from './operation-tree-test-fixtures'

function row(opId: string, over: Partial<OperationRow> = {}): OperationRow {
  return {
    opId,
    kind: 'copy',
    archiveSubkind: null,
    editedFile: null,
    editedIn: null,
    cutOff: null,
    initiator: 'user',
    executionStatus: 'done',
    rollbackState: 'rollbackable',
    notRollbackableReason: null,
    rollsBackOpId: null,
    inverseOpId: null,
    nothingRolledBack: false,
    sourceVolumeId: 'root',
    destVolumeId: null,
    startedAt: 1_700_000_000,
    endedAt: 1_700_000_010,
    itemCount: 3,
    itemsDone: 3,
    itemsSkipped: null,
    originalsKept: 0,
    bytesTotal: 0,
    searchCoverage: 'full',
    searchCoverageReason: null,
    agent: null,
    devSummary: null,
    ...over,
  }
}

const running = (opId: string) => row(opId, { executionStatus: 'running', rollbackState: 'notRollbackable' })
const rollingBack = (opId: string, inverseOpId: string | null) =>
  row(opId, { rollbackState: 'rollingBack', inverseOpId })

function queued(operationId: string, over: Partial<OperationSnapshot> = {}): OperationSnapshot {
  return {
    operationId,
    operationType: 'copy',
    status: 'running',
    source: null,
    destination: null,
    rollbackSupport: 'supported',
    reverses: null,
    error: null,
    notTransferred: null,
    canRetry: false,
    conflictPolicy: null,
    startedAt: null,
    items: null,
    ...over,
  }
}

/** The journal's row changes, as the backend writes it: always ahead of the queue's event. */
function journal(opId: string, over: Partial<OperationRow>): void {
  backend.journal = backend.journal.map((entry) => (entry.opId === opId ? { ...entry, ...over } : entry))
}

function queueSays(...operations: OperationSnapshot[]): void {
  backend.onChanged?.({ operations })
}

const shown = (opId: string) => operationLogState.entries.find((entry) => entry.opId === opId)

/** Every read the last event set off has answered: the double answers in microtasks, so one macrotask is past them all. */
const settled = () => new Promise<void>((resolve) => setTimeout(resolve))

let view: ReturnType<typeof mount> | null = null

async function openWith(rows: OperationRow[], options?: { startAt: 'newestRollbackable' }): Promise<HTMLElement> {
  backend.journal = rows
  await openOperationLog(options)
  const target = document.createElement('div')
  document.body.appendChild(target)
  view = mount(OperationLogDialog, { target, props: {} })
  await vi.waitFor(() => {
    expect(target.querySelector('.tree .column-list-row.is-data')).not.toBeNull()
  })
  return target
}

beforeEach(() => {
  document.body.innerHTML = ''
  backend.onChanged = null
  backend.stopped = 0
  backend.getRecentOperationLogEntries.mockReset()
  backend.getRecentOperationLogEntries.mockImplementation(({ limit, offset }) =>
    Promise.resolve(backend.journal.slice(offset, offset + limit)),
  )
  backend.getOperationLogDetail.mockReset()
  backend.getOperationLogDetail.mockImplementation((opId) => {
    const operation = backend.journal.find((entry) => entry.opId === opId)
    return Promise.resolve(operation === undefined ? null : { operation, items: [], totalItems: 0 })
  })
  backend.getOperationLogTree.mockReset()
  backend.getOperationLogTree.mockResolvedValue(treeView([fileRow(1, { label: 'a.txt' })]))
})

afterEach(() => {
  if (view) void unmount(view)
  view = null
  closeOperationLog()
})

describe('an operation that ends while the log is open', () => {
  it('says it finished, on the picked row, which reads its items again and keeps its place', async () => {
    const target = await openWith([row('newer'), running('copy'), row('older')])
    const list = target.querySelector<HTMLElement>('.op-list [role="grid"]')
    list?.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true }))
    await vi.waitFor(() => {
      expect(backend.getOperationLogTree.mock.lastCall?.[0]).toBe('copy')
    })
    const listedBefore = target.querySelector('[data-op-id="copy"]')
    backend.getOperationLogTree.mockClear()

    queueSays(queued('copy'))
    expect(backend.getOperationLogDetail).not.toHaveBeenCalled()
    journal('copy', { executionStatus: 'done', rollbackState: 'rollbackable' })
    queueSays()

    await vi.waitFor(() => {
      expect(target.querySelector('.op-badges')?.textContent).toContain('Finished')
    })
    expect(target.querySelector('.op-badges')?.textContent).toContain('Can roll back')
    await vi.waitFor(() => {
      expect(backend.getOperationLogTree).toHaveBeenCalledTimes(1)
    })
    expect(backend.getOperationLogTree.mock.lastCall?.[0]).toBe('copy')
    // The same row element in the same place: nothing re-listed, so nothing scrolled.
    expect(target.querySelector('[data-op-id="copy"]')).toBe(listedBefore)
    expect(operationLogState.entries.map((entry) => entry.opId)).toEqual(['newer', 'copy', 'older'])
    expect(backend.getRecentOperationLogEntries).toHaveBeenCalledTimes(1)
  })

  it('says a cancelled one was canceled, off the picked row, which stays as it is', async () => {
    const target = await openWith([row('picked'), running('copy')])
    backend.getOperationLogTree.mockClear()

    journal('copy', { executionStatus: 'canceled', rollbackState: 'rollbackable' })
    queueSays()

    await vi.waitFor(() => {
      expect(shown('copy')?.executionStatus).toBe('canceled')
    })
    flushSync()
    expect(target.querySelector('#op-head-picked')).not.toBeNull()
    expect(backend.getOperationLogTree).not.toHaveBeenCalled()
  })

  it('takes a retained failure as over, though the queue still lists it', async () => {
    await openWith([row('picked'), running('copy')])
    journal('copy', { executionStatus: 'failed' })
    queueSays(queued('copy', { status: 'failed' }))
    await vi.waitFor(() => {
      expect(shown('copy')?.executionStatus).toBe('failed')
    })
  })

  it('catches one that ends while the first page is still being read', async () => {
    backend.journal = [running('copy')]
    backend.getRecentOperationLogEntries.mockImplementationOnce(() => {
      const page = backend.journal
      journal('copy', { executionStatus: 'done' })
      queueSays()
      return Promise.resolve(page)
    })
    await openOperationLog()
    expect(shown('copy')?.executionStatus).toBe('done')
  })

  it('catches one listed by “Load more”', async () => {
    const page = Array.from({ length: OPERATION_LOG_PAGE }, (_, i) => row(`op-${String(i)}`))
    backend.journal = [...page, running('copy')]
    await openOperationLog()
    queueSays()
    backend.getRecentOperationLogEntries.mockImplementationOnce(() => {
      const more = backend.journal.slice(OPERATION_LOG_PAGE)
      journal('copy', { executionStatus: 'done' })
      return Promise.resolve(more)
    })
    await loadMoreOperations()
    expect(shown('copy')?.executionStatus).toBe('done')
  })
})

describe('a rollback of a row that isn’t picked', () => {
  it('says how it ended', async () => {
    await openWith([row('picked'), rollingBack('copy', 'undo')])
    queueSays(queued('undo', { reverses: 'copy' }))
    journal('copy', { rollbackState: 'partiallyRolledBack' })
    queueSays()
    await vi.waitFor(() => {
      expect(shown('copy')?.rollbackState).toBe('partiallyRolledBack')
    })
  })

  it('shows from the start when someone else began it, while it waits and when it ends', async () => {
    await openWith([row('picked'), row('copy')])
    // Waiting in the queue, the reversal isn't journaled yet, so the row can't name it.
    journal('copy', { rollbackState: 'rollingBack' })
    queueSays(queued('undo', { status: 'queued', reverses: 'copy' }))
    await vi.waitFor(() => {
      expect(shown('copy')?.rollbackState).toBe('rollingBack')
    })
    expect(backend.getRecentOperationLogEntries).toHaveBeenCalledTimes(2)

    journal('copy', { rollbackState: 'rolledBack', inverseOpId: 'undo' })
    queueSays()
    await vi.waitFor(() => {
      expect(shown('copy')?.rollbackState).toBe('rolledBack')
    })
    expect(backend.getRecentOperationLogEntries).toHaveBeenCalledTimes(2)
  })

  it('catches a quick one that was over before its dispatch answered', async () => {
    await openWith([row('picked'), row('copy')])
    journal('copy', { rollbackState: 'rolledBack', inverseOpId: 'undo' })
    queueSays()
    markOperationRollingBack('copy', 'undo')
    await vi.waitFor(() => {
      expect(shown('copy')?.rollbackState).toBe('rolledBack')
    })
  })
})

it('reads the picked row’s items again after a second try that began and ended between two reads', async () => {
  const partly = { rollbackState: 'partiallyRolledBack' as const }
  await openWith([row('copy', { ...partly, nothingRolledBack: true, inverseOpId: 'first-try' })])
  backend.getOperationLogTree.mockClear()
  // The state reads the same before and after; what came back doesn't.
  journal('copy', { nothingRolledBack: false, inverseOpId: 'second-try' })
  queueSays(queued('second-try', { reverses: 'copy' }))
  queueSays()
  await vi.waitFor(() => {
    expect(shown('copy')?.nothingRolledBack).toBe(false)
  })
  await vi.waitFor(() => {
    expect(backend.getOperationLogTree).toHaveBeenCalledTimes(1)
  })
})

describe('the reversal a rolling-back row names, which its Pause and Cancel command', () => {
  /** The journal names a reversal only once it runs, so while it waits a read finds none, or an earlier try's. */
  const waiting = (inverseOpId: string | null) => ({ rollbackState: 'rollingBack' as const, inverseOpId })

  it('stays the one just dispatched, when a read from before its answer lands after it', async () => {
    await openWith([row('picked'), row('copy')])
    let land: () => void = () => {}
    backend.getRecentOperationLogEntries.mockImplementationOnce(() => {
      const page = backend.journal
      return new Promise((resolve) => {
        land = () => {
          resolve(page)
        }
      })
    })
    journal('copy', waiting(null))
    queueSays(queued('undo', { status: 'queued', reverses: 'copy' }))
    await vi.waitFor(() => {
      expect(backend.getRecentOperationLogEntries).toHaveBeenCalledTimes(2)
    })
    markOperationRollingBack('copy', 'undo')
    land()
    await settled()
    expect(shown('copy')).toMatchObject({ rollbackState: 'rollingBack', inverseOpId: 'undo' })
  })

  it.each([
    { title: 'none', inJournal: null },
    { title: 'an earlier try', inJournal: 'first-try' },
  ])('stays the waiting one when the journal still names $title', async ({ inJournal }) => {
    await openWith([
      row('picked'),
      row('copy', { rollbackState: 'partiallyRolledBack', inverseOpId: inJournal }),
      row('b'),
    ])
    journal('copy', waiting(inJournal))
    // The dispatch answers before the queue's own event arrives.
    queueSays()
    markOperationRollingBack('copy', 'undo')
    await settled()
    const undo = queued('undo', { status: 'queued', reverses: 'copy' })
    queueSays(undo)
    // A reversal of another operation starts, so every listed row is read again.
    journal('b', { rollbackState: 'rollingBack', inverseOpId: 'undo-b' })
    queueSays(undo, queued('undo-b', { reverses: 'copy' }))
    await vi.waitFor(() => {
      expect(shown('b')?.rollbackState).toBe('rollingBack')
    })
    await settled()
    expect(shown('copy')).toMatchObject({ rollbackState: 'rollingBack', inverseOpId: 'undo' })

    journal('copy', { rollbackState: 'rolledBack', inverseOpId: 'undo' })
    queueSays()
    await vi.waitFor(() => {
      expect(shown('copy')?.rollbackState).toBe('rolledBack')
    })
  })
})

it('keeps a rollback just dispatched over a read from before it', async () => {
  await openWith([row('picked'), running('copy')])
  let answer: (detail: unknown) => void = () => {}
  backend.getOperationLogDetail.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        answer = resolve
      }),
  )
  journal('copy', { executionStatus: 'done', rollbackState: 'rollbackable' })
  const before = backend.journal.find((entry) => entry.opId === 'copy')
  queueSays()
  await vi.waitFor(() => {
    expect(backend.getOperationLogDetail).toHaveBeenCalledTimes(1)
  })
  journal('copy', { rollbackState: 'rollingBack', inverseOpId: 'undo' })
  queueSays(queued('undo', { reverses: 'copy' }))
  markOperationRollingBack('copy', 'undo')
  answer({ operation: before, items: [], totalItems: 0 })
  await settled()
  expect(shown('copy')?.rollbackState).toBe('rollingBack')

  journal('copy', { rollbackState: 'rolledBack' })
  queueSays()
  await vi.waitFor(() => {
    expect(shown('copy')?.rollbackState).toBe('rolledBack')
  })
})

it('reads a busy queue’s hundreds of updates in a few passes, and only the rows that ended', async () => {
  await openWith([row('picked'), running('copy'), ...Array.from({ length: 40 }, (_, i) => row(`old-${String(i)}`))])
  const others = Array.from({ length: 300 }, (_, i) => queued(`other-${String(i)}`))
  for (let left = others.length; left >= 0; left--) queueSays(queued('copy'), ...others.slice(0, left))
  await settled()
  expect(backend.getOperationLogDetail).not.toHaveBeenCalled()
  expect(backend.getRecentOperationLogEntries).toHaveBeenCalledTimes(1)

  journal('copy', { executionStatus: 'done' })
  for (let left = others.length; left >= 0; left--) queueSays(...others.slice(0, left))
  await vi.waitFor(() => {
    expect(shown('copy')?.executionStatus).toBe('done')
  })
  await settled()
  expect(backend.getOperationLogDetail.mock.calls.length).toBeLessThanOrEqual(2)
})

it('leaves a row the journal no longer has as it was, with the cursor on it', async () => {
  const target = await openWith([running('gone'), row('older')])
  backend.journal = backend.journal.filter((entry) => entry.opId !== 'gone')
  queueSays()
  await settled()
  expect(operationLogState.entries.map((entry) => entry.opId)).toEqual(['gone', 'older'])
  expect(target.querySelector('#op-head-gone')).not.toBeNull()
})

it('never puts an older answer over a newer one', async () => {
  await openWith([row('picked'), rollingBack('copy', 'undo')])
  // The first read is slow and answers from before the end.
  let answer: (detail: unknown) => void = () => {}
  backend.getOperationLogDetail.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        answer = resolve
      }),
  )
  queueSays()
  await vi.waitFor(() => {
    expect(backend.getOperationLogDetail).toHaveBeenCalledTimes(1)
  })
  journal('copy', { rollbackState: 'rolledBack' })
  queueSays()
  answer({ operation: rollingBack('copy', 'undo'), items: [], totalItems: 0 })
  await vi.waitFor(() => {
    expect(shown('copy')?.rollbackState).toBe('rolledBack')
  })
})

it('stops listening once it closes', async () => {
  await openWith([running('copy')])
  closeOperationLog()
  expect(backend.stopped).toBe(1)
  queueSays()
  expect(backend.getOperationLogDetail).not.toHaveBeenCalled()
})

describe('where the cursor starts', () => {
  const FROM_UNDO = { startAt: 'newestRollbackable' } as const
  const rolledBack = (opId: string) => row(opId, { rollbackState: 'rolledBack', initiator: 'aiClient' })
  const deleted = (opId: string) => row(opId, { kind: 'delete', rollbackState: 'notRollbackable' })
  const pickedOp = (target: HTMLElement) => target.querySelector('[id^="op-head-"]')?.id.replace('op-head-', '')
  const mixed = () => [
    running('running'),
    rolledBack('agent-1'),
    rollingBack('agent-2', 'undo'),
    deleted('gone'),
    row('agent-move', { initiator: 'aiClient' }),
    row('own-move'),
  ]

  it('is the newest operation that can still be rolled back from ⌘Z, whoever started it', async () => {
    const target = await openWith(mixed(), FROM_UNDO)
    expect(pickedOp(target)).toBe('agent-move')
    expect(backend.getOperationLogTree.mock.lastCall?.[0]).toBe('agent-move')
    // The rows above stay listed.
    expect(operationLogState.entries).toHaveLength(6)
  })

  it('scrolls the list to it', async () => {
    const scrolled = vi.spyOn(Element.prototype, 'scrollIntoView')
    onTestFinished(() => {
      scrolled.mockRestore()
    })
    const target = await openWith(mixed(), FROM_UNDO)
    await tick()
    const inView = scrolled.mock.contexts.map((row) => (row as Element).querySelector('[data-op-id]'))
    expect(inView).toEqual([target.querySelector('[data-op-id="agent-move"]')])
  })

  it('counts one that was rolled back in part, since the rest still can be', async () => {
    const target = await openWith(
      [rolledBack('a'), row('partly', { rollbackState: 'partiallyRolledBack' }), row('own-move')],
      FROM_UNDO,
    )
    expect(pickedOp(target)).toBe('partly')
  })

  it('is the newest row from ⌥⌘L, also after ⌘Z opened the log elsewhere', async () => {
    const fromUndo = await openWith(mixed(), FROM_UNDO)
    expect(pickedOp(fromUndo)).toBe('agent-move')
    if (view) await unmount(view)
    closeOperationLog()

    const target = await openWith(mixed())
    expect(pickedOp(target)).toBe('running')
  })

  it('is the newest row from ⌘Z when nothing can be rolled back', async () => {
    const target = await openWith([rolledBack('a'), deleted('b')], FROM_UNDO)
    expect(pickedOp(target)).toBe('a')
    expect(backend.getRecentOperationLogEntries).toHaveBeenCalledTimes(1)
  })

  it('stays with the person once they moved, whatever happens to the rows', async () => {
    const target = await openWith([rolledBack('a'), row('b'), row('c')], FROM_UNDO)
    const list = target.querySelector<HTMLElement>('.op-list [role="grid"]')
    list?.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true }))
    flushSync()
    expect(pickedOp(target)).toBe('c')
    journal('b', { rollbackState: 'rollingBack' })
    queueSays(queued('undo', { reverses: 'copy' }))
    await settled()
    expect(pickedOp(target)).toBe('c')
  })

  describe('past the first page', () => {
    const spent = (count: number) => Array.from({ length: count }, (_, i) => rolledBack(`spent-${String(i)}`))

    it('lists everything down to the operation, and “Load more” goes on from there', async () => {
      const older = Array.from({ length: OPERATION_LOG_PAGE - 1 }, (_, i) => row(`older-${String(i)}`))
      const target = await openWith([...spent(70), row('own-move'), ...older], FROM_UNDO)
      expect(pickedOp(target)).toBe('own-move')
      expect(operationLogState.entries.slice(0, 71).map((entry) => entry.opId)).toEqual([
        ...spent(70).map((entry) => entry.opId),
        'own-move',
      ])
      expect(operationLogState.hasMore).toBe(true)

      await loadMoreOperations()
      expect(operationLogState.entries.map((entry) => entry.opId)).toEqual(backend.journal.map((entry) => entry.opId))
      expect(operationLogState.hasMore).toBe(false)
      expect(pickedOp(target)).toBe('own-move')
    })

    it('opens on the first page as ever when none of the looked-at ones can be rolled back', async () => {
      const target = await openWith(spent(ROLLBACK_LOOK_BACK + 100), FROM_UNDO)
      expect(pickedOp(target)).toBe('spent-0')
      expect(operationLogState.entries).toHaveLength(OPERATION_LOG_PAGE)
      expect(operationLogState.hasMore).toBe(true)
      expect(backend.getRecentOperationLogEntries).toHaveBeenCalledTimes(2)
    })

    it('opens on the first page when looking further goes wrong', async () => {
      backend.getRecentOperationLogEntries
        .mockImplementationOnce(({ limit }) => Promise.resolve(backend.journal.slice(0, limit)))
        .mockRejectedValueOnce(new Error('db locked'))
      const target = await openWith(spent(70), FROM_UNDO)
      expect(pickedOp(target)).toBe('spent-0')
      expect(operationLogState.loadError).toBe(false)
      expect(operationLogState.hasMore).toBe(true)
    })
  })
})
