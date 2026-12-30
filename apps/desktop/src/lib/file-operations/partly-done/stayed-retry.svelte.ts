/**
 * Retry of what a job left behind, from the summary or a queue row: one press, one new operation.
 *
 * The backend finds every source again before the new operation has a row, which can take a while on a
 * slow server. So a press shows at once that it's starting, and a second one does nothing.
 */

import { retryFailedOperation } from '#lib/tauri-commands/index.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { getAppLogger } from '#lib/logging/logger.js'
import type { TransferOperationType, WriteOperationError } from '#lib/file-explorer/types.js'
import { getUserFriendlyMessage } from '../transfer/transfer-error-messages'

const log = getAppLogger('transferProgress')

export interface StayedRetryInputs {
  operationId: () => string | null
  operationType: () => TransferOperationType
  /** The new operation runs under this id; the kept row is gone. ❗ Not called once the caller's view is
   *  gone: another one may be up by then, and the operation shows in the corner and the queue. */
  onStarted?: (operationId: string) => void
}

export function createStayedRetry(inputs: StayedRetryInputs) {
  let starting = $state(false)
  /** Why it didn't start, in the app's words. */
  let refusal = $state<string | null>(null)

  let gone = false
  $effect(() => () => {
    gone = true
  })

  async function press(): Promise<void> {
    const operationId = inputs.operationId()
    if (starting || operationId === null) return
    // Read now: the caller's view, and its props, can be gone by the time the start answers.
    const operationType = inputs.operationType()
    starting = true
    refusal = null
    try {
      const outcome = await retryFailedOperation(operationId)
      if (outcome.kind === 'started') {
        // ❗ Still `starting`: whoever shows this goes away with the row, and a press in between is a second one.
        if (!gone) inputs.onStarted?.(outcome.operationId)
        return
      }
      refusal = tString('fileOperations.partlyDone.nothingToRetry')
    } catch (error) {
      log.warn('Retrying what op={operationId} left behind was refused: {error}', { operationId, error })
      refusal = getUserFriendlyMessage(error as WriteOperationError, operationType, null).title
    }
    starting = false
  }

  return {
    press,
    get starting(): boolean {
      return starting
    },
    get refusal(): string | null {
      return refusal
    },
  }
}
