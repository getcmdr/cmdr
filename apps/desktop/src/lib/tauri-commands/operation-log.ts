// Operation log: the recent-operations feed, one operation's detail, its item tree, and undo.

import {
  commands,
  events,
  type Initiator,
  type OperationRow,
  type OperationItemView,
  type OperationTreeRequest,
  type OperationUndoOutcome,
  type RollbackDispatch,
  type RollbackSelection,
  type SkipBreakdown,
  type SkipReason,
  type UndoReport,
} from '#lib/ipc/bindings.js'
import { throwRollbackRefusal } from '#lib/operation-log/rollback-refusal.js'
import { forwardIpc, listenEvent, listenVoidEvent, unwrapIpc } from './ipc-types'

export type {
  OperationRow,
  OperationItemView,
  OperationTreeRequest,
  OperationUndoOutcome,
  RollbackDispatch,
  SkipBreakdown,
  SkipReason,
  UndoReport,
}

export const getOperationLogTree = unwrapIpc(() => commands.getOperationLogTree)

export const startOperationLogTreeBackfill = unwrapIpc(() => commands.startOperationLogTreeBackfill)

export const cancelOperationLogTreeBackfill = forwardIpc(() => commands.cancelOperationLogTreeBackfill)

export const onOperationLogTreeBackfill = listenEvent(() => events.operationLogTreeBackfill)

export const onOperationLogTreeIndexesSettled = listenVoidEvent(() => events.operationLogTreeIndexesSettled)

/** One operation's header plus a page of its items, dir prefixes resolved to full paths. */
export interface OperationLogDetail {
  operation: OperationRow
  items: OperationItemView[]
  /** Total item count across every `rowRole`, so the caller knows if more items exist. */
  totalItems: number
}

export const getRecentOperationLogEntries = unwrapIpc(() => commands.getRecentOperationLogEntries)

export const getOperationLogDetail = unwrapIpc(() => commands.getOperationLogDetail)

/**
 * **Pass the ids in the order they were APPLIED**: the backend reverses them newest
 * first, and the apply order breaks a same-second tie.
 */
export const undoOperations = unwrapIpc(() => commands.undoOperations)

/**
 * Roll ONE operation back, and hand the reversal to the operation queue.
 *
 * Resolves as soon as the inverse is queued, not when it finishes: from that moment
 * the reversal is a normal managed operation, so the status corner and the queue
 * window own it. An `Ok` also means the operation is already recorded as rolling
 * back, so a caller can flip its own row without re-reading the journal.
 *
 * A refusal arrives TYPED (`asRollbackRefusal`), because each reason gets its own
 * sentence: already rolling back, already rolled back, a drive that went away.
 *
 * `selection` narrows it to what the item tree has checked: send back the normalized
 * selection the tree last answered with. `null` (the default) reverses everything
 * that still awaits it, which is also "Roll back the rest".
 */
export async function rollbackOperation(
  operationId: string,
  initiator: Initiator,
  selection: RollbackSelection | null = null,
): Promise<RollbackDispatch> {
  const res = await commands.rollbackOperation(operationId, initiator, selection)
  if (res.status === 'error') throwRollbackRefusal(res.error)
  return res.data
}
