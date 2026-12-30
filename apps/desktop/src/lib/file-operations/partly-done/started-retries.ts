/**
 * The Retries this window started and is about to show, by the new operation's id.
 *
 * "Show" looks an operation up among the rows the queue sent. A Retry of one small file is over before
 * its row gets here, so what to show is kept here instead, and the dialog reads how it ended from the
 * operation's session, which replays an ending.
 */

import type { AdoptedOperationData } from '#lib/file-explorer/pane/dialogs/dialog-props.js'
import { requestForegroundOperation } from '#lib/tauri-commands/index.js'
import { getAppLogger } from '#lib/logging/logger.js'

const log = getAppLogger('transferProgress')

const started = new Map<string, AdoptedOperationData>()

/** Opens the progress dialog on `operation`, a Retry that just started. Close the dialog it came from first. */
export function showStartedRetry(operation: AdoptedOperationData): void {
  started.set(operation.operationId, operation)
  requestForegroundOperation(operation.operationId).catch((error: unknown) => {
    started.delete(operation.operationId)
    // It runs on, and the corner and the queue show it.
    log.warn('Could not show the Retry op={operationId}: {error}', { operationId: operation.operationId, error })
  })
}

/** What {@link showStartedRetry} kept for `operationId`, once. */
export function takeStartedRetry(operationId: string): AdoptedOperationData | null {
  const operation = started.get(operationId) ?? null
  started.delete(operationId)
  return operation
}
