import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import type {
  OperationSnapshot,
  TransferActivity,
  WriteCancelledEvent,
  WriteConflictEvent,
  WriteProgressEvent,
} from '#lib/ipc/bindings.js'

// Hoisted: `vi.mock`'s factory runs before the module body, so the mock it
// closes over has to exist by then.
//
// `resolveWriteConflict`'s real signature (`write-operations.ts`) is positional all the
// way down to the raw IPC binding, so the exposed mock stays positional too; the inner
// `resolveWriteConflictMock` is what tests actually assert against, as a named payload so
// a future edit can't silently swap `conflictId` and `applyToAll`.
const { listOperationsMock, commandMocks, resolveWriteConflictMock } = vi.hoisted(() => {
  const resolveWriteConflictMock = vi.fn<
    (payload: { operationId: string; conflictId: number; resolution: string; applyToAll: boolean }) => Promise<string>
  >(() => Promise.resolve('resolved'))
  return {
    listOperationsMock: vi.fn<() => Promise<OperationSnapshot[]>>(() => Promise.resolve([])),
    resolveWriteConflictMock,
    commandMocks: {
      pauseOperation: vi.fn<(id: string) => Promise<void>>(() => Promise.resolve()),
      resumeOperation: vi.fn<(id: string) => Promise<void>>(() => Promise.resolve()),
      cancelOperation: vi.fn<(id: string) => Promise<void>>(() => Promise.resolve()),
      cancelWriteOperation: vi.fn<(id: string, rollback: boolean) => Promise<void>>(() => Promise.resolve()),
      resolveWriteConflict: (operationId: string, conflictId: number, resolution: string, applyToAll: boolean) =>
        resolveWriteConflictMock({ operationId, conflictId, resolution, applyToAll }),
    },
  }
})

vi.mock('#lib/tauri-commands/index.js', () => ({
  listOperations: listOperationsMock,
  ...commandMocks,
  onWriteProgress: vi.fn(() => Promise.resolve(() => {})),
  onWriteComplete: vi.fn(() => Promise.resolve(() => {})),
  onWriteError: vi.fn(() => Promise.resolve(() => {})),
  onWriteCancelled: vi.fn(() => Promise.resolve(() => {})),
  onWriteSettled: vi.fn(() => Promise.resolve(() => {})),
  onWriteConflict: vi.fn(() => Promise.resolve(() => {})),
  onWriteConflictResolved: vi.fn(() => Promise.resolve(() => {})),
  onOperationsChanged: vi.fn(() => Promise.resolve(() => {})),
}))

import { createOperationEventFanout, type OperationEventFanout } from './operation-event-fanout'
import { createOperationSession, type OperationSession } from './operation-session.svelte'
import { FRESH_AFTER_MS, STANDSTILL_MS } from './speed-freshness'

function snapshot(
  id: string,
  status: OperationSnapshot['status'] = 'running',
  over: Partial<OperationSnapshot> = {},
): OperationSnapshot {
  return {
    operationId: id,
    operationType: 'copy',
    status,
    source: '/src',
    destination: '/dst',
    rollbackSupport: 'supported',
    reverses: null,
    error: null,
    canRetry: false,
    conflictPolicy: null,
    startedAt: null,
    items: null,
    ...over,
  }
}

const NOT_ROLLED_BACK: WriteCancelledEvent['rollback'] = {
  outcome: 'notRolledBack',
  reversed: 0,
  skips: [],
  stagedLeftovers: [],
  originalsStillInPlace: null,
  recovered: [],
}

function progress(id: string, over: Partial<WriteProgressEvent> = {}): WriteProgressEvent {
  return {
    operationId: id,
    operationType: 'copy',
    phase: 'copying',
    currentFile: 'file',
    filesDone: 1,
    filesTotal: 10,
    bytesDone: 50,
    bytesTotal: 1000,
    ...over,
  }
}

/** A promise plus its resolver, so a test decides exactly when an async
 *  dependency settles (and can leave it pending indefinitely). */
function deferred<T>(): { promise: Promise<T>; resolve: (value: T) => void } {
  let resolve!: (value: T) => void
  const promise = new Promise<T>((r) => {
    resolve = r
  })
  return { promise, resolve }
}

/** A fan-out plus one session on it, inside a reactive scope so the session's
 *  derived state has somewhere to live. `before` runs against the fan-out while
 *  the operation is still unclaimed. */
function harness(before?: (fanout: OperationEventFanout) => void) {
  const fanout = createOperationEventFanout()
  before?.(fanout)
  let session!: OperationSession
  const stopScope = $effect.root(() => {
    session = createOperationSession('a', fanout)
  })
  // An arrow property, not a method: tests destructure it off the harness.
  const dispose = (): void => {
    session.dispose()
    stopScope()
    fanout.dispose()
  }
  return { fanout, session, dispose }
}

/** What a cross-volume transfer says about itself on each tick. */
function activity(over: Partial<TransferActivity> = {}): TransferActivity {
  return {
    inFlight: 1,
    stillForSeconds: 0,
    waitingOn: 'moving',
    openingSource: false,
    sourceInboundBytesPerSecond: null,
    reconnectingVolume: null,
    itemsInUse: null,
    ...over,
  }
}

/** Ticks that all move a byte or more, one every 200 ms, until the numbers have been measured afresh.
 *  Needs fake timers. */
function moveUntilFresh(fanout: OperationEventFanout, from: number, over: Partial<WriteProgressEvent> = {}): void {
  for (let passed = 0; passed <= FRESH_AFTER_MS; passed += 200) {
    fanout._testEmit({ kind: 'progress', event: progress('a', { bytesDone: from + passed, ...over }) })
    vi.advanceTimersByTime(200)
  }
}

/** Lets the seed's `list_operations()` promise and its continuation run. */
async function settleSeed(): Promise<void> {
  await listOperationsMock.mock.results[0]?.value
  await Promise.resolve()
}

/** The clash a parked operation is waiting on. `conflictId` defaults to the
 *  operation's first one; a test raising a second clash overrides it, because
 *  that number is what an answer names. */
function conflict(id: string, over: Partial<WriteConflictEvent> = {}): WriteConflictEvent {
  return {
    operationId: id,
    conflictId: 1,
    sourcePath: '/src/f',
    destinationPath: '/dst/f',
    sourceSize: { kind: 'exact', bytes: 1 },
    destinationSize: { kind: 'exact', bytes: 2 },
    sourceModified: null,
    destinationModified: null,
    destinationIsNewer: false,
    sizeDifference: 1,
    ...over,
  }
}

beforeEach(() => {
  listOperationsMock.mockReset()
  listOperationsMock.mockResolvedValue([])
  for (const mock of [
    commandMocks.pauseOperation,
    commandMocks.resumeOperation,
    commandMocks.cancelOperation,
    commandMocks.cancelWriteOperation,
    resolveWriteConflictMock,
  ]) {
    mock.mockReset()
  }
  commandMocks.pauseOperation.mockResolvedValue(undefined)
  commandMocks.resumeOperation.mockResolvedValue(undefined)
  commandMocks.cancelOperation.mockResolvedValue(undefined)
  commandMocks.cancelWriteOperation.mockResolvedValue(undefined)
  resolveWriteConflictMock.mockResolvedValue('resolved')
})

afterEach(() => {
  vi.useRealTimers()
})

describe('seeding', () => {
  it('recovers an operation the window has heard nothing about', async () => {
    listOperationsMock.mockResolvedValue([snapshot('a', 'paused')])
    const { session, dispose } = harness()

    await settleSeed()

    expect(session.status).toBe('paused')
    expect(session.settled).toBe(false)
    dispose()
  })

  it('resolves an operation the registry has never heard of as already over, once nothing trails the miss', async () => {
    vi.useFakeTimers()
    listOperationsMock.mockResolvedValue([snapshot('someone-else')])
    const { session, dispose } = harness()

    await settleSeed()
    expect(session.settled, 'a terminal event may still be on its way').toBe(false)
    vi.advanceTimersByTime(1_000)

    expect(session.settled).toBe(true)
    expect(session.outcome).toEqual({ kind: 'gone' })
    dispose()
  })

  /**
   * ❗ The registry answers on the command channel and the terminal events travel on
   * the event channel, so a seed can come back empty BEFORE the `write-cancelled`
   * the backend emitted ahead of the removal reaches the window. Seen on a cold main
   * window when a Cancel landed within milliseconds of the start: the dialog closed
   * as "already over", skipping the cancel acknowledgement and its rollback toast
   * (`mtp-cancel-volume-settled.spec.ts`, 2026-11-18).
   */
  it('lets a terminal event that trails a seed miss decide the outcome', async () => {
    vi.useFakeTimers()
    listOperationsMock.mockResolvedValue([])
    const { fanout, session, dispose } = harness()

    await settleSeed()
    fanout._testEmit({
      kind: 'cancelled',
      event: {
        operationId: 'a',
        operationType: 'delete',
        filesProcessed: 0,
        rollback: {
          outcome: 'notRolledBack',
          reversed: 0,
          skips: [],
          stagedLeftovers: [],
          originalsStillInPlace: null,
          recovered: [],
        },
      },
    })
    vi.runAllTimers()

    expect(session.outcome?.kind).toBe('cancelled')
    dispose()
  })

  it('lets a terminal event that lands mid-seed win over the seed', async () => {
    // The interleaving is explicit: the seed stays pending until this test says
    // otherwise, so it can't pass on incidental microtask ordering.
    const pendingSeed = deferred<OperationSnapshot[]>()
    listOperationsMock.mockReturnValue(pendingSeed.promise)
    const { fanout, session, dispose } = harness()

    fanout._testEmit({
      kind: 'complete',
      event: { operationId: 'a', operationType: 'copy', filesProcessed: 3, filesSkipped: 0, bytesProcessed: 30 },
    })
    // The registry still had the operation when the seed was taken.
    pendingSeed.resolve([snapshot('a', 'running')])
    await settleSeed()

    expect(session.outcome?.kind).toBe('complete')
    expect(session.status).toBeNull()
    dispose()
  })

  it('presents a seeded scanning operation as live and counting, not as stuck at zero', async () => {
    // What a reload lands on mid-scan: a `Running` record with no progress yet,
    // whose first tick counts with both totals still at 0.
    listOperationsMock.mockResolvedValue([snapshot('a', 'running')])
    const { fanout, session, dispose } = harness()
    await settleSeed()

    fanout._testEmit({
      kind: 'progress',
      event: progress('a', {
        phase: 'scanning',
        filesDone: 120,
        dirsDone: 7,
        bytesDone: 4096,
        filesTotal: 0,
        bytesTotal: 0,
        currentDir: '/src/deep',
        expectedFilesTotal: 500,
      }),
    })

    expect(session.status).toBe('running')
    expect(session.phase).toBe('scanning')
    expect(session.settled).toBe(false)
    expect(session.scan.filesFound).toBe(120)
    expect(session.scan.dirsFound).toBe(7)
    expect(session.scan.bytesFound).toBe(4096)
    expect(session.scan.currentDir).toBe('/src/deep')
    expect(session.scan.expectedFilesTotal).toBe(500)
    // No ETA is invented while the totals are unknown.
    expect(session.etaSecondsDisplay).toBeNull()
    dispose()
  })

  it('reads what the fan-out buffered before it existed, and skips the seed for it', async () => {
    listOperationsMock.mockResolvedValue([snapshot('a', 'running')])
    const { session, dispose } = harness((fanout) => {
      fanout._testEmit({ kind: 'progress', event: progress('a', { bytesDone: 900 }) })
      fanout._testEmit({
        kind: 'cancelled',
        event: {
          operationId: 'a',
          operationType: 'copy',
          filesProcessed: 4,
          rollback: {
            outcome: 'notRolledBack',
            reversed: 0,
            skips: [],
            stagedLeftovers: [],
            originalsStillInPlace: null,
            recovered: [],
          },
        },
      })
    })

    expect(session.outcome?.kind).toBe('cancelled')
    expect(session.readout?.bytesDone).toBe(900)
    // Not merely discarded: never asked for. Every view of every row would
    // otherwise cost an IPC round trip for an answer the attach already gave.
    expect(listOperationsMock).not.toHaveBeenCalled()

    await settleSeed()

    expect(session.status).toBeNull()
    dispose()
  })

  /**
   * A rollback emits progress and no terminal event. One that keeps a compressed
   * archive takes two milliseconds, so its tick is all a session ever hears, and the
   * operation log said "Rolling back" for good (hands-on test of batch 2, 2026-12-23).
   */
  it('asks about an operation it only knows a tick of, and calls it over once the registry has no row', async () => {
    vi.useFakeTimers()
    listOperationsMock.mockResolvedValue([snapshot('someone-else')])
    const { session, dispose } = harness((fanout) => {
      fanout._testEmit({ kind: 'snapshot', operations: [snapshot('someone-else')] })
      fanout._testEmit({ kind: 'progress', event: progress('a', { phase: 'rolling_back' }) })
    })

    await settleSeed()
    vi.advanceTimersByTime(1_000)

    expect(session.outcome).toEqual({ kind: 'gone' })
    dispose()
  })

  it('takes the row for an operation it only knew a tick of', async () => {
    listOperationsMock.mockResolvedValue([snapshot('a', 'paused')])
    const { session, dispose } = harness((fanout) => {
      fanout._testEmit({ kind: 'progress', event: progress('a', { bytesDone: 900 }) })
    })

    await settleSeed()

    expect(session.status).toBe('paused')
    expect(session.readout?.bytesDone).toBe(900)
    dispose()
  })

  describe('while it is asking', () => {
    const tick = { kind: 'progress', event: progress('a', { phase: 'rolling_back' }) } as const

    it('still calls a rollback over when the registry says it left before the answer comes', async () => {
      vi.useFakeTimers()
      const { fanout, session, dispose } = harness((before) => {
        before._testEmit(tick)
      })

      fanout._testEmit({ kind: 'snapshot', operations: [] })
      await vi.advanceTimersByTimeAsync(1_000)

      expect(session.outcome).toEqual({ kind: 'gone' })
      dispose()
    })

    it('asks again when a row comes back for an operation the registry let go of meanwhile', async () => {
      vi.useFakeTimers()
      const asked = deferred<OperationSnapshot[]>()
      listOperationsMock.mockReturnValueOnce(asked.promise)
      const { fanout, session, dispose } = harness((before) => {
        before._testEmit(tick)
      })

      fanout._testEmit({ kind: 'snapshot', operations: [] })
      asked.resolve([snapshot('a', 'running')])
      await vi.advanceTimersByTimeAsync(1_000)

      expect(session.status).toBeNull()
      expect(session.outcome).toEqual({ kind: 'gone' })
      dispose()
    })

    it('asks again after a tick that trails the miss, and then calls it over', async () => {
      vi.useFakeTimers()
      const { fanout, session, dispose } = harness()

      await vi.advanceTimersByTimeAsync(500)
      fanout._testEmit(tick)
      await vi.advanceTimersByTimeAsync(500)
      expect(session.settled, 'a tick just came').toBe(false)
      await vi.advanceTimersByTimeAsync(1_000)

      expect(session.outcome).toEqual({ kind: 'gone' })
      dispose()
    })

    it('never calls a rollback over that is still running, whatever it heard first', async () => {
      vi.useFakeTimers()
      // The first answer misses it; the ones after have it.
      listOperationsMock.mockResolvedValueOnce([]).mockResolvedValue([snapshot('a', 'running')])
      const { fanout, session, dispose } = harness((before) => {
        before._testEmit(tick)
      })

      for (let i = 0; i < 10; i++) {
        await vi.advanceTimersByTimeAsync(300)
        fanout._testEmit(tick)
      }

      expect(session.outcome).toBeNull()
      expect(session.status).toBe('running')
      expect(session.leftRegistry).toBe(false)
      dispose()
    })
  })
})

describe('derived read state', () => {
  /**
   * ❗ **A retained `failed` row is an ending the session can read on its own.** A
   * move that failed before its start command returned was claimed first by
   * another view (its failure row appeared in the registry), which drained the
   * buffered `write-error`; the progress dialog then got a FRESH session with only
   * the row, and spun on "Verifying before move… 0 files" forever (QA round 2, M5).
   */
  it('resolves as the error a retained failed row carries, with no event to go on', () => {
    const error = {
      type: 'permission_denied' as const,
      path: '/a/locked.txt',
      message: 'EPERM',
      errno: 1,
      refusal: 'systemProtected' as const,
      refusedFolder: null,
      side: 'source' as const,
    }
    const { session, dispose } = harness((fanout) => {
      fanout._testEmit({ kind: 'snapshot', operations: [snapshot('a', 'failed', { operationType: 'move', error })] })
    })

    expect(session.outcome).toEqual({
      kind: 'error',
      event: { operationId: 'a', operationType: 'move', error, progressAtStop: null },
    })
    dispose()
  })

  it('settles on a terminal event, never on leaving the snapshot', () => {
    const { fanout, session, dispose } = harness()

    fanout._testEmit({ kind: 'snapshot', operations: [snapshot('a')] })
    fanout._testEmit({ kind: 'snapshot', operations: [] })
    expect(session.settled).toBe(false)
    expect(session.status).toBe('running')

    fanout._testEmit({ kind: 'settled', event: { operationId: 'a', operationType: 'copy' } })
    // `write-settled` says the task tore down; it doesn't say how it ended.
    expect(session.settleEventReceived).toBe(true)
    expect(session.settled).toBe(false)

    fanout._testEmit({
      kind: 'error',
      event: {
        operationId: 'a',
        operationType: 'copy',
        error: { type: 'source_not_found', path: '/src' },
        progressAtStop: null,
      },
    })
    expect(session.settled).toBe(true)
    expect(session.outcome?.kind).toBe('error')
    dispose()
  })

  it('keeps the first outcome when a second terminal event follows', () => {
    const { fanout, session, dispose } = harness()

    fanout._testEmit({
      kind: 'complete',
      event: { operationId: 'a', operationType: 'copy', filesProcessed: 2, filesSkipped: 0, bytesProcessed: 20 },
    })
    fanout._testEmit({
      kind: 'cancelled',
      event: {
        operationId: 'a',
        operationType: 'copy',
        filesProcessed: 2,
        rollback: {
          outcome: 'notRolledBack',
          reversed: 0,
          skips: [],
          stagedLeftovers: [],
          originalsStillInPlace: null,
          recovered: [],
        },
      },
    })

    expect(session.outcome?.kind).toBe('complete')
    dispose()
  })

  it('smooths the ETA across ticks with one smoother', () => {
    const { fanout, session, dispose } = harness()

    fanout._testEmit({ kind: 'progress', event: progress('a', { etaSeconds: 100 }) })
    expect(session.etaSecondsDisplay).toBe(100)
    fanout._testEmit({ kind: 'progress', event: progress('a', { etaSeconds: 200 }) })
    // 100 + 0.25 * (200 - 100): one smoother carried across ticks, not a re-warm.
    expect(session.etaSecondsDisplay).toBe(125)
    dispose()
  })

  it('drops the speed but keeps the countdown while the operation is paused, then shows fresh ones', () => {
    vi.useFakeTimers()
    const { fanout, session, dispose } = harness()

    fanout._testEmit({ kind: 'snapshot', operations: [snapshot('a', 'running')] })
    fanout._testEmit({
      kind: 'progress',
      event: progress('a', { bytesPerSecond: 4096, filesPerSecond: 1905, etaSeconds: 58 }),
    })
    expect(session.bytesPerSecondDisplay).toBe(4096)
    expect(session.filesPerSecondDisplay).toBe(1905)
    expect(session.etaSecondsDisplay).toBe(58)

    // A paused transfer emits no further ticks, so the last measured SPEED sits
    // there describing a copy that isn't moving. The time left is a different
    // claim: the backend leaves the paused seconds out of its rate window, so
    // "58s left" is still what remains once the user presses Resume — which is
    // the number they paused to think about.
    fanout._testEmit({ kind: 'snapshot', operations: [snapshot('a', 'paused')] })
    expect(session.bytesPerSecondDisplay).toBeNull()
    expect(session.filesPerSecondDisplay).toBeNull()
    expect(session.etaSecondsDisplay).toBe(58)

    // Resumed: neither number comes back until the copy has moved long enough to be measured, so a
    // nonsense "29h 19m left" can't flash.
    vi.advanceTimersByTime(60_000)
    fanout._testEmit({ kind: 'snapshot', operations: [snapshot('a', 'running')] })
    expect(session.bytesPerSecondDisplay).toBeNull()
    expect(session.etaSecondsDisplay).toBeNull()
    fanout._testEmit({
      kind: 'progress',
      event: progress('a', { bytesDone: 51, bytesPerSecond: 1, etaSeconds: 105_540 }),
    })
    expect(session.etaSecondsDisplay).toBeNull()

    moveUntilFresh(fanout, 100, { bytesPerSecond: 2048, etaSeconds: 40 })
    expect(session.bytesPerSecondDisplay).toBe(2048)
    expect(session.etaSecondsDisplay).toBe(40)
    dispose()
  })

  it('drops the speed but keeps the countdown while a clash waits for an answer', () => {
    const { fanout, session, dispose } = harness()

    // Not paused: an operation parked on a conflict prompt is still `running`.
    // The backend's own wait classification is what says a person is deciding.
    fanout._testEmit({ kind: 'snapshot', operations: [snapshot('a', 'running')] })
    fanout._testEmit({
      kind: 'progress',
      event: progress('a', {
        bytesPerSecond: 4096,
        filesPerSecond: 1905,
        etaSeconds: 58,
        activity: {
          inFlight: 1,
          stillForSeconds: 0,
          waitingOn: 'conflict',
          openingSource: false,
          sourceInboundBytesPerSecond: null,
          reconnectingVolume: null,
          itemsInUse: null,
        },
      }),
    })

    expect(session.bytesPerSecondDisplay).toBeNull()
    expect(session.filesPerSecondDisplay).toBeNull()
    expect(session.etaSecondsDisplay).toBe(58)
    dispose()
  })

  it('drops the speed but keeps the countdown while a dropped server is on its way back', () => {
    const { fanout, session, dispose } = harness()

    // The backend ticks through this wait with its last measured rate, so "Waiting for trips to come
    // back…" stood beside "99 MB/s" for as long as the server was away.
    fanout._testEmit({ kind: 'snapshot', operations: [snapshot('a', 'running')] })
    fanout._testEmit({
      kind: 'progress',
      event: progress('a', {
        bytesPerSecond: 4096,
        filesPerSecond: 1905,
        etaSeconds: 58,
        activity: {
          inFlight: 1,
          stillForSeconds: 0,
          waitingOn: 'reconnecting',
          openingSource: false,
          sourceInboundBytesPerSecond: null,
          reconnectingVolume: 'trips',
          itemsInUse: null,
        },
      }),
    })

    expect(session.bytesPerSecondDisplay).toBeNull()
    expect(session.filesPerSecondDisplay).toBeNull()
    expect(session.etaSecondsDisplay).toBe(58)

    // Canceled while it waits: the "Canceling…" window has no speed to show either.
    fanout._testEmit({
      kind: 'cancelled',
      event: {
        operationId: 'a',
        operationType: 'copy',
        filesProcessed: 0,
        rollback: {
          outcome: 'notRolledBack',
          reversed: 0,
          skips: [],
          stagedLeftovers: [],
          originalsStillInPlace: null,
          recovered: [],
        },
      },
    })
    expect(session.bytesPerSecondDisplay).toBeNull()
    dispose()
  })

  it('shows the speed again once the copy keeps moving after the server came back', () => {
    vi.useFakeTimers()
    const { fanout, session, dispose } = harness()

    fanout._testEmit({ kind: 'snapshot', operations: [snapshot('a', 'running')] })
    const away = activity({ waitingOn: 'reconnecting', reconnectingVolume: 'trips' })
    fanout._testEmit({
      kind: 'progress',
      event: progress('a', { bytesPerSecond: 4096, etaSeconds: 58, activity: away }),
    })
    expect(session.bytesPerSecondDisplay).toBeNull()

    // The wait's end re-sends the last tick, with the numbers from before it.
    fanout._testEmit({
      kind: 'progress',
      event: progress('a', { bytesPerSecond: 4096, etaSeconds: 58, activity: activity() }),
    })
    expect(session.bytesPerSecondDisplay).toBeNull()
    expect(session.etaSecondsDisplay).toBeNull()

    moveUntilFresh(fanout, 100, { bytesPerSecond: 2048, etaSeconds: 40, activity: activity() })
    expect(session.bytesPerSecondDisplay).toBe(2048)
    expect(session.etaSecondsDisplay).toBe(40)
    dispose()
  })

  it('drops the scan rates while a dropped server is awaited, and measures them afresh after', () => {
    vi.useFakeTimers()
    const { fanout, session, dispose } = harness()
    const activity = {
      inFlight: 0,
      stillForSeconds: 0,
      openingSource: false,
      sourceInboundBytesPerSecond: null,
      itemsInUse: null,
    }
    const away = { ...activity, waitingOn: 'reconnecting' as const, reconnectingVolume: 'trips' }
    const scanned = (files: number, more: Partial<WriteProgressEvent> = {}) => {
      fanout._testEmit({
        kind: 'progress',
        event: progress('a', { phase: 'scanning', filesDone: files, bytesDone: files * 10, ...more }),
      })
    }

    fanout._testEmit({ kind: 'snapshot', operations: [snapshot('a', 'running')] })
    scanned(10)
    vi.advanceTimersByTime(1000)
    scanned(30)
    expect(session.scan.filesPerSecond).toBe(20)

    // The backend re-sends its newest tick as the wait starts and as it ends, with the same tallies.
    scanned(30, { activity: away })
    expect(session.scan.filesPerSecond).toBeNull()
    expect(session.scan.bytesPerSecond).toBeNull()
    expect(session.scan.filesFound).toBe(30)

    // The minute away belongs to no rate: neither a zero nor a crawl as the scan goes on.
    vi.advanceTimersByTime(60_000)
    scanned(30)
    expect(session.scan.filesPerSecond).toBeNull()
    vi.advanceTimersByTime(1000)
    scanned(50)
    expect(session.scan.filesPerSecond).toBe(20)
    dispose()
  })

  it('keeps showing the speed while a slow device rests for less than five seconds', () => {
    vi.useFakeTimers()
    const { fanout, session, dispose } = harness()
    const numbers = { bytesPerSecond: 4096, filesPerSecond: 1905, etaSeconds: 58 }

    fanout._testEmit({ kind: 'snapshot', operations: [snapshot('a', 'running')] })
    fanout._testEmit({ kind: 'progress', event: progress('a', { ...numbers, activity: activity() }) })
    vi.advanceTimersByTime(STANDSTILL_MS - 1)
    fanout._testEmit({
      kind: 'progress',
      event: progress('a', { ...numbers, activity: activity({ stillForSeconds: 4, waitingOn: 'destination' }) }),
    })

    expect(session.bytesPerSecondDisplay).toBe(4096)
    expect(session.etaSecondsDisplay).toBe(58)
    expect(session.fadedNumbers).toBeNull()
    dispose()
  })

  it('fades the speed and the time left once nothing has moved for five seconds, and back in with fresh ones', () => {
    vi.useFakeTimers()
    const { fanout, session, dispose } = harness()

    // No `activity`, like a local copy: nothing ticks and nothing says it stands still.
    fanout._testEmit({ kind: 'snapshot', operations: [snapshot('a', 'running')] })
    fanout._testEmit({
      kind: 'progress',
      event: progress('a', { bytesPerSecond: 4096, filesPerSecond: 1905, etaSeconds: 58 }),
    })
    vi.advanceTimersByTime(STANDSTILL_MS)
    expect(session.bytesPerSecondDisplay).toBeNull()
    expect(session.filesPerSecondDisplay).toBeNull()
    expect(session.etaSecondsDisplay).toBeNull()
    // What was on screen stays readable for the fade, and only for that.
    expect(session.fadedNumbers).toEqual({ bytesPerSecond: 4096, filesPerSecond: 1905, etaSeconds: 58 })

    // The first tick that moves still measures the wait: 19 kB/s and 29 hours left.
    vi.advanceTimersByTime(24_000)
    fanout._testEmit({
      kind: 'progress',
      event: progress('a', { bytesDone: 60, bytesPerSecond: 19, etaSeconds: 105_540 }),
    })
    expect(session.bytesPerSecondDisplay).toBeNull()
    expect(session.etaSecondsDisplay).toBeNull()

    moveUntilFresh(fanout, 100, { bytesPerSecond: 2048, filesPerSecond: 9, etaSeconds: 40 })
    expect(session.bytesPerSecondDisplay).toBe(2048)
    expect(session.filesPerSecondDisplay).toBe(9)
    // Taken as is, ❌ never blended with the hours before it.
    expect(session.etaSecondsDisplay).toBe(40)
    expect(session.fadedNumbers).toBeNull()
    dispose()
  })

  it('fades nothing while the operation is paused, however long', () => {
    vi.useFakeTimers()
    const { fanout, session, dispose } = harness()

    fanout._testEmit({ kind: 'snapshot', operations: [snapshot('a', 'running')] })
    fanout._testEmit({ kind: 'progress', event: progress('a', { bytesPerSecond: 4096, etaSeconds: 58 }) })
    fanout._testEmit({ kind: 'snapshot', operations: [snapshot('a', 'paused')] })
    vi.advanceTimersByTime(60_000)
    expect(session.etaSecondsDisplay).toBe(58)
    expect(session.fadedNumbers).toBeNull()

    // Resumed: only the time left was on screen, so only that is there to fade.
    fanout._testEmit({ kind: 'snapshot', operations: [snapshot('a', 'running')] })
    expect(session.fadedNumbers).toEqual({ bytesPerSecond: null, filesPerSecond: null, etaSeconds: 58 })
    dispose()
  })

  describe('the wait for a file in use', () => {
    const waitingFor = (itemsInUse: { name: string | null; count: number } | null): TransferActivity | null =>
      itemsInUse && {
        inFlight: 0,
        stillForSeconds: 0,
        waitingOn: 'inUse',
        openingSource: false,
        sourceInboundBytesPerSecond: null,
        reconnectingVolume: null,
        itemsInUse,
      }

    function watching(): {
      tick: (activity: TransferActivity | null) => void
      line: () => unknown
      dispose: () => void
    } {
      vi.useFakeTimers()
      const { fanout, session, dispose } = harness()
      return {
        tick: (activity) => {
          fanout._testEmit({ kind: 'progress', event: progress('a', { phase: 'rolling_back', activity }) })
        },
        line: () => session.activityDisplay?.itemsInUse ?? null,
        dispose,
      }
    }

    it('stays up between one busy file and the next, and goes soon after the last', () => {
      const { tick, line, dispose } = watching()
      const file = { name: 'a.jpg', count: 1 }
      const several = { name: null, count: 2 }

      tick(waitingFor(file))
      expect(line()).toEqual(file)

      // The try between two waits. However many ticks it takes, they don't hold the line up.
      tick(null)
      vi.advanceTimersByTime(300)
      tick(null)
      expect(line()).toEqual(file)
      tick(waitingFor(several))
      expect(line()).toEqual(several)
      vi.advanceTimersByTime(5_000)
      expect(line()).toEqual(several)

      tick(null)
      vi.advanceTimersByTime(300)
      tick(null)
      vi.advanceTimersByTime(100)
      expect(line()).toBeNull()
      dispose()
    })

    it('goes at once when the operation ends or is paused', () => {
      const { tick, line, dispose } = watching()
      tick(waitingFor({ name: 'a.jpg', count: 1 }))
      const paused = waitingFor({ name: null, count: 1 })
      tick(paused && { ...paused, waitingOn: 'paused', itemsInUse: null })
      expect(line()).toBeNull()
      dispose()

      const ended = harness()
      ended.fanout._testEmit({
        kind: 'progress',
        event: progress('a', { activity: waitingFor({ name: 'a.jpg', count: 1 }) }),
      })
      ended.fanout._testEmit({ kind: 'progress', event: progress('a', { activity: null }) })
      expect(ended.session.activityDisplay).not.toBeNull()
      ended.fanout._testEmit({
        kind: 'cancelled',
        event: { operationId: 'a', operationType: 'copy', filesProcessed: 1, rollback: NOT_ROLLED_BACK },
      })
      expect(ended.session.activityDisplay).toBeNull()
      ended.dispose()
    })

    // A pause sends no tick of its own, and neither does an undo from the history when it ends:
    // the registry is all that says so.
    it('goes at once when the registry says the operation is paused or gone', () => {
      const says: ((fanout: OperationEventFanout) => void)[] = [
        (fanout) => {
          fanout._testEmit({ kind: 'snapshot', operations: [snapshot('a', 'paused')] })
        },
        (fanout) => {
          fanout._testEmit({ kind: 'snapshot', operations: [] })
        },
      ]
      for (const say of says) {
        const { fanout, session, dispose } = harness()
        fanout._testEmit({ kind: 'snapshot', operations: [snapshot('a')] })
        fanout._testEmit({
          kind: 'progress',
          event: progress('a', { activity: waitingFor({ name: 'a.jpg', count: 1 }) }),
        })
        expect(session.activityDisplay?.waitingOn).toBe('inUse')
        say(fanout)
        expect(session.activityDisplay).toBeNull()
        dispose()
      }
    })
  })

  it('re-warms the ETA and drops the scan rates when the phase changes', () => {
    vi.useFakeTimers()
    const { fanout, session, dispose } = harness()

    fanout._testEmit({ kind: 'progress', event: progress('a', { phase: 'scanning', filesDone: 10, bytesDone: 100 }) })
    vi.advanceTimersByTime(1000)
    fanout._testEmit({ kind: 'progress', event: progress('a', { phase: 'scanning', filesDone: 30, bytesDone: 300 }) })
    expect(session.scan.filesPerSecond).toBe(20)

    fanout._testEmit({ kind: 'progress', event: progress('a', { phase: 'copying', etaSeconds: 60 }) })
    expect(session.scan.filesPerSecond).toBeNull()
    // The write phase's first ETA is adopted as-is, never blended with the scan's.
    expect(session.etaSecondsDisplay).toBe(60)
    dispose()
  })

  it('clears the ETA across compression finalization and output transfer boundaries', () => {
    const { fanout, session, dispose } = harness()

    fanout._testEmit({ kind: 'progress', event: progress('a', { phase: 'compressing', etaSeconds: 60 }) })
    expect(session.etaSecondsDisplay).toBe(60)

    fanout._testEmit({
      kind: 'progress',
      event: progress('a', { phase: 'finishing_compression', bytesTotal: 0, filesTotal: 0, etaSeconds: null }),
    })
    expect(session.etaSecondsDisplay).toBeNull()

    fanout._testEmit({ kind: 'progress', event: progress('a', { phase: 'transferring', etaSeconds: 25 }) })
    expect(session.etaSecondsDisplay).toBe(25)
    fanout._testEmit({
      kind: 'progress',
      event: progress('a', { phase: 'finishing_transfer', bytesTotal: 0, filesTotal: 0, etaSeconds: null }),
    })
    expect(session.etaSecondsDisplay).toBeNull()
    dispose()
  })

  it('drops the scan rates while the operation is paused, and keeps the tallies', () => {
    // A paused walk parks between entries and emits nothing, so the last
    // measured rate would sit on screen describing a scan that is standing
    // still — the same reason the write phase's speed goes away. The counts
    // stay: they are what the walk found, and that is still true.
    vi.useFakeTimers()
    const { fanout, session, dispose } = harness()

    fanout._testEmit({ kind: 'snapshot', operations: [snapshot('a', 'running')] })
    fanout._testEmit({ kind: 'progress', event: progress('a', { phase: 'scanning', filesDone: 10, bytesDone: 100 }) })
    vi.advanceTimersByTime(1000)
    fanout._testEmit({ kind: 'progress', event: progress('a', { phase: 'scanning', filesDone: 30, bytesDone: 300 }) })
    expect(session.scan.filesPerSecond).toBe(20)

    fanout._testEmit({ kind: 'snapshot', operations: [snapshot('a', 'paused')] })
    expect(session.scan.filesPerSecond).toBeNull()
    expect(session.scan.bytesPerSecond).toBeNull()
    expect(session.scan.filesFound).toBe(30)

    fanout._testEmit({ kind: 'snapshot', operations: [snapshot('a', 'running')] })
    expect(session.scan.filesPerSecond).toBe(20)
    dispose()
  })

  it('holds the conflict the operation is parked on', () => {
    const { fanout, session, dispose } = harness()

    fanout._testEmit({ kind: 'conflict', event: conflict('a') })

    expect(session.conflict?.sourcePath).toBe('/src/f')
    dispose()
  })

  it('lets go of the clash once the operation has ended, with no retraction for it', () => {
    // A cancel takes a parked clash away without answering it, so no
    // `conflictResolved` ever names it: the ending is the only word a view gets.
    // Holding the clash past it would leave a cancelled operation asking a
    // question the backend has already dropped.
    const { fanout, session, dispose } = harness()
    fanout._testEmit({
      kind: 'progress',
      event: progress('a', {
        activity: {
          inFlight: 1,
          stillForSeconds: 0,
          waitingOn: 'conflict',
          openingSource: false,
          sourceInboundBytesPerSecond: null,
          reconnectingVolume: null,
          itemsInUse: null,
        },
      }),
    })
    fanout._testEmit({ kind: 'conflict', event: conflict('a') })
    expect(session.awaitingAnswer).toBe(true)

    fanout._testEmit({
      kind: 'cancelled',
      event: {
        operationId: 'a',
        operationType: 'move',
        filesProcessed: 0,
        rollback: {
          outcome: 'notRolledBack',
          reversed: 0,
          skips: [],
          stagedLeftovers: [],
          originalsStillInPlace: null,
          recovered: [],
        },
      },
    })

    expect(session.conflict).toBeNull()
    expect(session.awaitingAnswer).toBe(false)
    dispose()
  })

  it('stops reading the stream once disposed', () => {
    const { fanout, session } = harness()
    fanout._testEmit({ kind: 'progress', event: progress('a', { bytesDone: 10 }) })
    session.dispose()

    fanout._testEmit({ kind: 'progress', event: progress('a', { bytesDone: 999 }) })

    expect(session.readout?.bytesDone).toBe(10)
    fanout.dispose()
  })
})

describe('commands', () => {
  it('toggles the way the registry snapshot points, not the way the progress event does', async () => {
    const { fanout, session, dispose } = harness()
    // The trap in one emit pair: a parked operation's last tick still says
    // `copying`, and no further tick comes, so the snapshot is the only thing
    // that knows it stopped.
    fanout._testEmit({ kind: 'progress', event: progress('a', { phase: 'copying' }) })
    fanout._testEmit({ kind: 'snapshot', operations: [snapshot('a', 'paused')] })

    await session.togglePause()

    expect(commandMocks.resumeOperation).toHaveBeenCalledWith('a')
    expect(commandMocks.pauseOperation).not.toHaveBeenCalled()
    dispose()
  })

  it('holds what a comparison said before the session existed', () => {
    const { session, dispose } = harness((fanout) => {
      fanout._testEmit({ kind: 'conflict', event: conflict('a') })
      fanout._testEmit({
        kind: 'compareProgress',
        event: { operationId: 'a', conflictId: 1, bytesCompared: 1, totalBytes: 2 },
      })
      fanout._testEmit({ kind: 'compared', event: { operationId: 'a', conflictId: 1, verdict: { type: 'same' } } })
    })
    expect(session.conflictCompare).toMatchObject({ conflictId: 1, verdict: { type: 'same' } })
    dispose()
  })

  it.each(['resolved', 'already_resolved', 'no_pending_conflict', 'unknown_operation'] as const)(
    'lets go of the clash on a %s verdict, because the question is over either way',
    async (outcome) => {
      resolveWriteConflictMock.mockResolvedValueOnce(outcome)
      const { fanout, session, dispose } = harness()
      fanout._testEmit({ kind: 'conflict', event: conflict('a') })

      expect(await session.resolveConflict(1, 'overwrite', false)).toBe(outcome)

      expect(session.conflict).toBeNull()
      dispose()
    },
  )

  it('lets go of the clash it answered, and keeps one that arrived while it was answering', async () => {
    // The reported wedge: the backend raises the next clash in the same breath
    // as it takes the answer for this one, so the fan-out delivers it while the
    // IPC promise is still in the air. Clearing whatever sits in the slot when
    // the answer returns throws that newer clash away, and the transfer parks
    // forever with no prompt on screen.
    const { fanout, session, dispose } = harness()
    fanout._testEmit({ kind: 'conflict', event: conflict('a') })
    resolveWriteConflictMock.mockImplementationOnce(() => {
      fanout._testEmit({ kind: 'conflict', event: conflict('a', { conflictId: 2, destinationPath: '/dst/next' }) })
      return Promise.resolve('resolved')
    })

    expect(await session.resolveConflict(1, 'skip', false)).toBe('resolved')

    expect(session.conflict?.conflictId).toBe(2)
    expect(session.conflict?.destinationPath).toBe('/dst/next')
    dispose()
  })

  it('lets go of a clash somebody else answered', () => {
    // Nothing was called here: an agent answered over MCP, or another window
    // won the race. The operation says the clash is over, and this view has to
    // stop showing it — a modal asking a question with no answer left to give
    // also blocks everything new behind it.
    const { fanout, session, dispose } = harness()
    fanout._testEmit({ kind: 'conflict', event: conflict('a') })

    fanout._testEmit({ kind: 'conflictResolved', event: { operationId: 'a', conflictId: 1 } })

    expect(session.conflict).toBeNull()
    expect(resolveWriteConflictMock).not.toHaveBeenCalled()
    dispose()
  })

  it('keeps a newer clash when the retraction names the older one', () => {
    // Same race as the answering path: the operation raises its next clash the
    // moment it takes an answer, so the retraction for the old one can land
    // with the new one already on screen.
    const { fanout, session, dispose } = harness()
    fanout._testEmit({ kind: 'conflict', event: conflict('a') })
    fanout._testEmit({ kind: 'conflict', event: conflict('a', { conflictId: 2, destinationPath: '/dst/next' }) })

    fanout._testEmit({ kind: 'conflictResolved', event: { operationId: 'a', conflictId: 1 } })

    expect(session.conflict?.conflictId).toBe(2)
    dispose()
  })

  it('keeps the clash when the answer never landed', async () => {
    resolveWriteConflictMock.mockRejectedValueOnce(new Error('ipc down'))
    const { fanout, session, dispose } = harness()
    fanout._testEmit({ kind: 'conflict', event: conflict('a') })

    expect(await session.resolveConflict(1, 'overwrite', false)).toBeNull()

    expect(session.conflict?.sourcePath).toBe('/src/f')
    dispose()
  })

  it('answers a clash it never saw, because the backend is the one that arbitrates', async () => {
    // A view can adopt an operation whose `write-conflict` went to a session
    // that has since been let go. Refusing here would leave the user clicking a
    // button that does nothing; the backend's verdict is the only authority.
    const { session, dispose } = harness()

    expect(await session.resolveConflict(7, 'skip', true)).toBe('resolved')

    expect(resolveWriteConflictMock).toHaveBeenCalledWith({
      operationId: 'a',
      conflictId: 7,
      resolution: 'skip',
      applyToAll: true,
    })
    dispose()
  })

  it('issues a cancel through the manager, so a queued operation is dropped too', async () => {
    const { session, dispose } = harness()

    expect(await session.cancel()).toBe(true)

    expect(commandMocks.cancelOperation).toHaveBeenCalledWith('a')
    expect(session.cancelling).toBe(true)
    dispose()
  })
})

describe('leaving the registry', () => {
  it('says so once a snapshot arrives without the operation it held', () => {
    const { session, fanout, dispose } = harness((f) => {
      f._testEmit({ kind: 'snapshot', operations: [snapshot('a')] })
    })

    expect(session.leftRegistry).toBe(false)

    fanout._testEmit({ kind: 'snapshot', operations: [] })

    expect(session.leftRegistry).toBe(true)
    // Membership, not an outcome. The backend let the operation go; nothing here
    // knows HOW it ended, and claiming otherwise would let a removal that beat
    // its own `write-complete` across the channels write the wrong ending.
    expect(session.settled).toBe(false)
    expect(session.outcome).toBeNull()
    dispose()
  })

  it('ignores a snapshot that arrives before the operation ever appears in one', () => {
    // The reversal is registered before its dispatch returns, but the
    // `operations-changed` naming it can land after the view has already bound.
    // A snapshot in that window doesn't carry the operation, and reading that as
    // "it left" would take the controls off one about to start.
    const { session, fanout, dispose } = harness()

    fanout._testEmit({ kind: 'snapshot', operations: [snapshot('someone-else')] })
    expect(session.leftRegistry).toBe(false)

    fanout._testEmit({ kind: 'snapshot', operations: [snapshot('a')] })
    expect(session.leftRegistry).toBe(false)
    expect(session.status).toBe('running')
    dispose()
  })

  it('takes the operation back when the registry names it again', () => {
    const { session, fanout, dispose } = harness((f) => {
      f._testEmit({ kind: 'snapshot', operations: [snapshot('a')] })
    })

    fanout._testEmit({ kind: 'snapshot', operations: [] })
    expect(session.leftRegistry).toBe(true)

    fanout._testEmit({ kind: 'snapshot', operations: [snapshot('a', 'paused')] })
    expect(session.leftRegistry).toBe(false)
    dispose()
  })
})
