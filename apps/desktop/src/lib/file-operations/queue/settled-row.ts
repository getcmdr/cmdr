/** What a row says and offers once its operation is over and the queue kept it. */

import type { OperationSnapshot } from '#lib/tauri-commands/index.js'
import type { WriteOperationError } from '#lib/file-explorer/types.js'
import type { MessageKey } from '#lib/intl/keys.gen.js'
import { offersRetry } from '../transfer/transfer-error-display-meta'
import { factsOfRow, partlyDoneTitle } from '../partly-done/partly-done-wording'

/** Reasons whose cure is outside the app: the row is still there once the person put the folder back, so it
 *  offers Retry. ❌ Not the error dialog, which would only meet the same missing folder. */
const CURED_OUTSIDE: ReadonlySet<WriteOperationError['type']> = new Set([
  'destination_not_found',
  'destination_not_a_folder',
])

/**
 * Whether the row offers Retry. The backend kept how the operation started (`canRetry`); a stopped one's
 * reason has to be one worth retrying as well (`offersRetry`, the error dialog's rule), and for a partly
 * done one the backend has looked at the reasons already.
 */
export function offersRowRetry({ status, canRetry, error }: OperationSnapshot): boolean {
  if (!canRetry) return false
  if (status === 'partly_done') return true
  return status === 'failed' && error !== null && (offersRetry(error) || CURED_OUTSIDE.has(error.type))
}

/** "Copied 696 of 700 files", in place of "Copying": for a partly done row, and a stopped copy or move
 *  that had got anywhere. `null` for any other. */
export function settledTitle(snapshot: OperationSnapshot): string | null {
  const facts = factsOfRow(snapshot)
  if (facts === null || (snapshot.status !== 'partly_done' && facts.done === 0)) return null
  // A stopped Retry of one is its own job in the list, so its row counts its own files.
  return partlyDoneTitle(snapshot.status === 'partly_done' ? facts : { ...facts, retryOf: null })
}

/** What the row's Retry says: "Copy the rest" on a stopped copy or move that had got anywhere, as its
 *  dialog does, since it covers files the job never got to. */
export function rowRetryKey(snapshot: OperationSnapshot): MessageKey {
  if (snapshot.status !== 'failed' || settledTitle(snapshot) === null) return 'queue.row.retry'
  return snapshot.operationType === 'move' ? 'fileOperations.partlyDone.moveRest' : 'fileOperations.partlyDone.copyRest'
}
