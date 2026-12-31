/** What a stop dialog and a queue row advise when a missing right stopped the job and "Move the rest" is there. */

import type { TransferOperationType, WriteOperationError } from '#lib/file-explorer/types.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { joinSentences } from '#lib/intl/sentence-join.js'
import type { FriendlyErrorMessage } from './transfer-error-catalog'
import { getUserFriendlyMessage } from './transfer-error-messages'

/**
 * `message`, for a job a missing right stopped, beside the `button` that goes on from there. ❗ In place of "delete
 * the original yourself": the button does that, and looks at both files first.
 */
export function besideTheRest(
  message: FriendlyErrorMessage,
  error: WriteOperationError,
  operationType: TransferOperationType,
  button: string,
): FriendlyErrorMessage {
  const advice =
    error.type === 'source_not_removed'
      ? getUserFriendlyMessage(error.cause, operationType).suggestion
      : message.suggestion
  const goesOn = tString('fileOperations.partlyDone.restOnceAllowed', { button })
  return { ...message, suggestion: joinSentences([advice, goesOn]) }
}
