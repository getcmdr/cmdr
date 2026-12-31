/** What the alert after a Cancel says of a rest that was canceled while it still waited in the queue. */

import type { WriteCancelledEvent } from '#lib/ipc/bindings.js'

/** The Cancel of an operation that never began sends no event, so this is the one its alert goes by: it did nothing
 *  itself, and what the job before it brought is still at the destination, for a move in both places. */
export function neverBeganEvent(operationId: string, operationType: 'copy' | 'move'): WriteCancelledEvent {
  return {
    operationId,
    operationType,
    filesProcessed: 0,
    rollback: {
      outcome: 'notRolledBack',
      reversed: 0,
      skips: [],
      stagedLeftovers: [],
      originalsStillInPlace: operationType === 'move' ? { count: 1, files: null } : null,
      recovered: [],
      goesOn: true,
    },
  }
}
