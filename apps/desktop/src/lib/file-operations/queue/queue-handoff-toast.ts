/**
 * The one toast every route into the background shows, in one shape: the
 * sentence saying where the job went, plus "Show in operation queue". The queue
 * window itself stays shut; the status corner's chip carries the job.
 *
 * Keyed to its job, so whatever later speaks for the job's ending (a trash's
 * Undo toast, the failure toast) replaces it via {@link dismissQueueHandoffToast}:
 * one keypress, one toast. A stop for an archive's password takes it down too. A clean copy's result speaks only while this is up
 * ({@link isQueueHandoffToastUp}).
 */

import { addToast, dismissToast, getToasts } from '#lib/ui/toast/index.js'
import { getMainWindowOperationRows } from './main-window-operations.svelte'
import QueueHandoffToastContent from './QueueHandoffToastContent.svelte'

export function queueHandoffToastId(operationId: string): string {
  return `queue-handoff:${operationId}`
}

export function showQueueHandoffToast(message: string, operationId: string): void {
  // A job that failed, or left files behind, before this toast could show already has the failure
  // toast speaking for it; "Sent to the background" beside it is stale.
  const isOver = getMainWindowOperationRows().some(
    (row) =>
      row.snapshot.operationId === operationId &&
      (row.snapshot.status === 'failed' || row.snapshot.status === 'partly_done'),
  )
  if (isOver) return
  addToast(QueueHandoffToastContent, {
    id: queueHandoffToastId(operationId),
    level: 'info',
    toastGroup: 'transfer-queue',
    props: { message },
  })
}

/**
 * The same toast for several jobs one press sent off together (extracting several archives), in place
 * of one each. Keyed to the batch by its first job, ❗ and not as that job's own toast: its ending
 * mustn't take down what speaks for the others.
 */
export function showQueueBatchHandoffToast(message: string, firstOperationId: string): void {
  addToast(QueueHandoffToastContent, {
    id: `queue-handoff-batch:${firstOperationId}`,
    level: 'info',
    toastGroup: 'transfer-queue',
    props: { message },
  })
}

/** Whether `operationId`'s own handoff toast is still up. */
export function isQueueHandoffToastUp(operationId: string): boolean {
  return getToasts().some((toast) => toast.id === queueHandoffToastId(operationId))
}

/** Takes `operationId`'s handoff toast down, if it's up. Called by what speaks for its ending. */
export function dismissQueueHandoffToast(operationId: string): void {
  dismissToast(queueHandoffToastId(operationId))
}
