/** Rows and lists for the partly-done specs. */

import type {
  NotTransferred,
  NotTransferredReason,
  OperationSnapshot,
  TransferTally,
  WriteCompleteEvent,
} from '#lib/ipc/bindings.js'

export function leftItem(
  path: string,
  kind: NotTransferredReason = 'permissionDenied',
): NotTransferred['items'][number] {
  return {
    path,
    isFolder: false,
    files: 1,
    holdsUncounted: false,
    reason: { type: 'io_error', path, message: 'no' },
    kind,
    originalStands: false,
  }
}

/** A list of `items`, with its reasons counted; `files` past them are the last reason's. */
export function leftList(items: NotTransferred['items'], over: Partial<NotTransferred> = {}): NotTransferred {
  const reasons: NonNullable<NotTransferred['reasons']> = []
  for (const { kind, files } of items) {
    const known = reasons.find((count) => count.reason === kind)
    if (known) known.files += files
    else reasons.push({ reason: kind, files })
  }
  return { files: items.length, items, reasons, retryMayHelp: true, notSure: [], tally: null, retryOf: null, ...over }
}

export const FOUR = leftList([
  leftItem('/card/photos/february/IMG_1.raw'),
  leftItem('/card/photos/february/IMG_2.raw'),
  leftItem('/card/photos/february/IMG_3.raw'),
  leftItem('/card/photos/march/IMG_4.raw'),
])

export function tally(over: Partial<TransferTally> = {}): TransferTally {
  return {
    total: 700,
    done: 696,
    inBothPlaces: 0,
    skipped: 0,
    notTransferred: 4,
    notSure: 0,
    notReached: 0,
    bytes: 1_000,
    elapsedMs: 2_000,
    ...over,
  }
}

export function completed(over: Partial<WriteCompleteEvent> = {}): WriteCompleteEvent {
  return {
    operationId: 'op-1',
    operationType: 'copy',
    filesProcessed: 700,
    filesSkipped: 4,
    bytesProcessed: 1_000,
    notTransferred: FOUR,
    ...over,
  }
}

/** A row the queue keeps, as `operations-changed` sends it: numbers and no items. */
export function keptRow(over: Partial<OperationSnapshot> = {}): OperationSnapshot {
  return {
    operationId: 'op-1',
    operationType: 'copy',
    status: 'partly_done',
    source: '/card/photos',
    destination: '/disk/backup',
    rollbackSupport: 'settled',
    reverses: null,
    error: null,
    notTransferred: { ...FOUR, items: [], tally: tally() },
    canRetry: true,
    conflictPolicy: null,
    startedAt: null,
    items: null,
    ...over,
  }
}
