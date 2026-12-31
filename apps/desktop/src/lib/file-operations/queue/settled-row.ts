/** What a row says and offers once its operation is over and the queue kept it. */

import type { OperationSnapshot } from '#lib/tauri-commands/index.js'
import type { MessageKey } from '#lib/intl/keys.gen.js'
import { isCuredOutside, isMissingRight, offersRetry } from '../transfer/transfer-error-display-meta'
import { factsOfRow, gotAnywhere, hasRest, partlyDoneTitle } from '../partly-done/partly-done-wording'

/**
 * Whether the row offers Retry. The backend kept how the operation started (`canRetry`); a stopped one's
 * reason has to be one worth retrying as well (`offersRetry`, the error dialog's rule), and for a partly
 * done one the backend has looked at the reasons already. After a missing right it's the rest or nothing.
 */
export function offersRowRetry(snapshot: OperationSnapshot): boolean {
  const { status, canRetry, error } = snapshot
  if (!canRetry) return false
  if (status === 'partly_done') return true
  if (status !== 'failed' || error === null) return false
  return offersRetry(error) || isCuredOutside(error) || offersRestAfterMissingRight(snapshot)
}

/** ❗ Only a copy's or a move's: another job (a synchronize run) that stopped for a right has no rest to speak of. ❌ Nor
 *  an extract's: its second start does the whole again, in a folder of its own. */
export function offersRestAfterMissingRight({
  operationType,
  error,
  canRetry,
  notTransferred,
  items,
}: OperationSnapshot): boolean {
  if (items?.extracts === true) return false
  if (!canRetry || error === null || !isMissingRight(error)) return false
  if (operationType !== 'copy' && operationType !== 'move') return false
  return hasRest(notTransferred?.tally, operationType === 'move')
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
 *  dialog does, since it covers files the job never got to. ❗ Also where every file so far is in both places, which
 *  moved none. ❌ Never on an extract, which starts over in a new folder. */
export function rowRetryKey(snapshot: OperationSnapshot): MessageKey {
  if (snapshot.items?.extracts === true) return 'queue.row.retry'
  if (snapshot.status !== 'failed' || !gotAnywhere(snapshot.notTransferred?.tally)) return 'queue.row.retry'
  return snapshot.operationType === 'move' ? 'fileOperations.partlyDone.moveRest' : 'fileOperations.partlyDone.copyRest'
}
