/**
 * Whether a finished BACKGROUND job says so with a toast. The plain "Copied 3 files" only takes the
 * place of the job's own "Sent to the background" while that's still up, since that would be stale;
 * an ordinary ending is worth no new toast. But nothing else on screen would say that originals
 * stayed behind, or that the files may not be on the disk yet.
 */

import { itemsDone } from '#lib/file-operations/transfer/transfer-complete-toast.js'
import { leftOutSentences } from '#lib/file-operations/transfer/compress-left-out.js'
import { lockedKeptSentences } from '#lib/file-operations/transfer/locked-kept.js'
import { skipReasonSentences } from '#lib/file-operations/transfer/skip-reasons.js'
import { leftBesidesUndated } from '#lib/file-operations/undated-originals-said.js'
import { getForegroundOperationId } from '#lib/file-operations/foreground-operation.svelte.js'
import { isQueueHandoffToastUp } from '#lib/file-operations/queue/queue-handoff-toast.js'
import { extractLandedNothing } from '../file-operations/extract-starts'
import type { TransferCompletePayload, TransferProgressPropsData } from './dialog-props'

/** Whether something stayed where it was, or out of what was made. */
function leftSomethingOut(payload: TransferCompletePayload): boolean {
  return (
    leftBesidesUndated(payload.appearedDuringMove) !== null ||
    lockedKeptSentences(payload.lockedKept).length > 0 ||
    leftOutSentences(payload.leftOut).length > 0 ||
    skipReasonSentences(payload.skipReasons).length > 0 ||
    payload.leftOutByFilter > 0 ||
    payload.outOfReach !== null
  )
}

/** Whether what was made isn't quite what the person would take it for. */
function madeSomethingToKnowAbout(payload: TransferCompletePayload): boolean {
  return (
    payload.durabilityUnconfirmed !== null ||
    payload.askedAboutArchive !== null ||
    (payload.keptAside?.length ?? 0) > 0 ||
    payload.unlistedInArchive > 0 ||
    payload.sourceUnchecked ||
    (payload.metadataLeftBehind?.classes.length ?? 0) > 0
  )
}

/**
 * - **A trash** always speaks, since its toast is how it's undone, unless it moved nothing: then the
 *   sources-gone toast has said why (`#lib/file-operations/sources-gone.svelte.ts`). One that kept a
 *   compress's originals because nothing could vouch for them still says so.
 * - **Any other** speaks when it ended with more than its counts, or while its handoff toast is up
 *   (unless it found nothing left to do, which the sources-gone toast has said). A view opened on it with Show says
 *   all that itself (`adopted-operation.svelte.ts`), so then this doesn't.
 */
export function backgroundEndingSpeaks(
  props: TransferProgressPropsData,
  payload: TransferCompletePayload,
  operationId: string,
): boolean {
  if (props.operationType === 'trash') return itemsDone(payload) > 0 || payload.appearedDuringMove !== null
  if (getForegroundOperationId() === operationId) return false
  if (leftSomethingOut(payload) || madeSomethingToKnowAbout(payload) || extractLandedNothing(props, payload))
    return true
  // One that left files behind has a notice of its own, which takes the handoff's place.
  if ((payload.leftBehind ?? 0) > 0) return false
  return !payload.nothingLeft && isQueueHandoffToastUp(operationId)
}
