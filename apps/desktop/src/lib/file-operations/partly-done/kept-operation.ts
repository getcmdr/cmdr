/** A row the queue keeps, turned back into the ending the progress dialog shows. */

import type { OperationSnapshot, RetryOf, WriteCompleteEvent } from '#lib/ipc/bindings.js'

export interface KeptEnding {
  event: WriteCompleteEvent
  elapsedMs: number | null
  retryOf: RetryOf | null
}

/**
 * `null` for a row that isn't a partly done one, or whose numbers nobody knows. ❗ `snapshot` comes from
 * `getKeptOperation`: the rows in `operations-changed` have no items.
 */
export function keptEndingOf(snapshot: OperationSnapshot): KeptEnding | null {
  const list = snapshot.notTransferred
  const tally = list?.tally
  if (snapshot.status !== 'partly_done' || !list || !tally) return null
  return {
    event: {
      operationId: snapshot.operationId,
      operationType: snapshot.operationType,
      filesProcessed: tally.total,
      filesSkipped: tally.total - tally.done - tally.inBothPlaces,
      bytesProcessed: tally.bytes,
      notTransferred: list,
    },
    elapsedMs: tally.elapsedMs,
    retryOf: list.retryOf ?? null,
  }
}
