/**
 * What the progress dialog's alert says about a canceled operation, and its done state about a finished one: its
 * title, the size / time / average-speed line, and the skipped line. Pure, so
 * the wording rules are pinned without rendering. The figures line holds
 * numbers, not text: the dialog renders sizes and rates through `<Size>` the way
 * every other readout does (`#lib/units`).
 */

import type { WriteCancelledEvent, WriteCompleteEvent } from '#lib/ipc/bindings.js'
import type { TransferOperationType } from '#lib/file-explorer/types.js'
import type { MessageKey } from '#lib/intl/keys.gen.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { formatInteger } from '#lib/intl/number-format.js'
import { joinSentences } from '#lib/intl/sentence-join.js'
import { attributeSkipSentences } from '../attributes/attributes-outcome'
import { askedAboutArchiveSentences } from './asked-about-archive'
import { broughtBeforeLines } from './brought-before'
import { landedMoveHeadline } from './cancel-rollback-toast'
import { leftOutSentences } from './compress-left-out'
import { leftOutByFilterSentences } from './left-out-by-filter'
import { lockedKeptSentences } from './locked-kept'
import { deletedFolders, itemsDone, trashedPhrase } from './transfer-complete-toast'
import { countsWithinReach } from './out-of-reach-toast'
import { skipReasonSentences, unexplainedSkips } from './skip-reasons'

/** Below this, a duration rounds to nothing worth reading and an average speed
 *  divides by noise. */
const MIN_TIMED_MS = 1_000

/** "Copied 1,234 files": what the operation DID, so the skips stay out of the
 *  count (they get their own line). A trash names files and folders when the counts of the
 *  picked items are known. */
export function doneTitle(
  operationType: TransferOperationType,
  event: WriteCompleteEvent,
  {
    fileCount,
    folderCount,
    extracted = false,
  }: { fileCount?: number; folderCount?: number; /** A copy that extracted an archive. */ extracted?: boolean } = {},
): string {
  const count = itemsDone(event)
  if (extracted) return tString('fileOperations.extract.titleDone', { count, countText: formatInteger(count) })
  if (operationType === 'trash') {
    const phrase = trashedPhrase(count, fileCount, folderCount, event.topLevelSkipped)
    if (phrase !== null) return tString('transfer.trashSplit', { phrase })
  }
  // One that only took empty folders counts no files.
  if (operationType === 'delete' && count === 0 && (event.foldersRemoved ?? 0) > 0) {
    return deletedFolders(event.foldersRemoved ?? 0)
  }
  if (operationType === 'tag') {
    return tString('fileOperations.transferProgress.titleDoneTagRename', { count, countText: formatInteger(count) })
  }
  return tString('fileOperations.transferProgress.titleDone', {
    type: operationType,
    count,
    countText: formatInteger(count),
  })
}

/** What the alert after a cancel needs from the event. */
export type CancelAcknowledgement = Pick<WriteCancelledEvent, 'operationType' | 'filesProcessed'> &
  Partial<Pick<WriteCancelledEvent['rollback'], 'originalsStillInPlace' | 'deletesUnanswered'>>

/** The operations whose alert after a cancel says how many items it had done, and the text each has. */
const COUNTED_CANCEL_KEYS: Partial<Record<CancelAcknowledgement['operationType'], MessageKey>> = {
  copy: 'fileOperations.transferProgress.canceledCopyMessage',
  move: 'fileOperations.transferProgress.canceledMoveMessage',
  trash: 'fileOperations.transferProgress.canceledTrashMessage',
  delete: 'fileOperations.transferProgress.canceledDeleteMessage',
}

/** The title of the alert after a cancel. `extracted`: a copy that was extracting an archive, which only
 *  the dialog that started it knows. */
export function canceledTitle(event: CancelAcknowledgement, { extracted = false } = {}): string {
  return extracted
    ? tString('fileOperations.extract.canceledTitle')
    : tString('fileOperations.transferProgress.canceledAlertTitle', { type: event.operationType })
}

/** What the alert after a cancel says became of the items. What a copy, a move, a trash, or a delete did
 *  stays done, so each says how many: the number the operation log has too.
 *  ❗ A move that copies first and stopped while clearing its originals has items in BOTH places, so
 *  "the rest are where they were" would hide them: it says how many originals are left instead.
 *  ❗ A delete with files the server never answered for can't say "the rest are still there", nor
 *  "No files were deleted": it only says that it stopped. */
export function canceledMessage(
  event: CancelAcknowledgement,
  {
    extracted = false,
    restIsCut = false,
  }: {
    extracted?: boolean
    /** The clipboard holds what a pasted cut didn't move (`cut-rest.svelte.ts`). */ restIsCut?: boolean
  } = {},
): string {
  const message = canceledOutcome(event, extracted)
  return restIsCut ? joinSentences([message, tString('fileOperations.transferProgress.pasteForRest')]) : message
}

function canceledOutcome(event: CancelAcknowledgement, extracted: boolean): string {
  if (event.originalsStillInPlace) return landedMoveHeadline(event.originalsStillInPlace)
  const counted = extracted ? 'fileOperations.extract.canceledMessage' : COUNTED_CANCEL_KEYS[event.operationType]
  if (counted !== undefined && (event.deletesUnanswered ?? 0) === 0) {
    return tString(counted, { count: event.filesProcessed, countText: formatInteger(event.filesProcessed) })
  }
  return tString('fileOperations.transferProgress.canceledAlertMessage', { type: event.operationType })
}

/** What was left out, a line each: "Skipped 12 files that already existed", then a counted sentence
 *  per reason the engine gave, Locked items first. Empty with nothing skipped. A Change attributes run says why its
 *  items stayed on one line (it has no "already existed"), and a compress which items its archive
 *  is missing, and how it went on after asking about an archive Cmdr can't open. */
export function doneSkippedLines(event: WriteCompleteEvent): string[] {
  if (event.operationType === 'attributes') {
    const sentences = attributeSkipSentences(event.attributeSkips)
    return sentences.length > 0 ? [joinSentences(sentences)] : []
  }
  if (event.operationType === 'compress') {
    const sentences = [...leftOutSentences(event.leftOut), ...askedAboutArchiveSentences(event.askedAboutArchive)]
    return [...(sentences.length > 0 ? [joinSentences(sentences)] : []), ...skipReasonSentences(event.skipReasons)]
  }
  const counted = countedSkips(event)
  return [
    ...broughtBeforeLines(event.filesBroughtBefore, event.operationType === 'move'),
    ...(counted === null ? [] : [counted]),
    ...leftOutByFilterSentences(event.leftOutByFilter),
    ...lockedKeptSentences(event.lockedKept),
    ...skipReasonSentences(event.skipReasons),
  ]
}

/** The skips' own count line, or `null` when there are none to count there. */
function countedSkips(event: WriteCompleteEvent): string | null {
  if (event.filesSkipped <= 0) return null
  // What couldn't be reached was never there already: the warning toast says it (`out-of-reach-toast.ts`).
  const filesSkipped =
    countsWithinReach(event).filesSkipped - (event.notTransferred?.files ?? 0) - (event.filesBroughtBefore ?? 0)
  if (filesSkipped <= 0) return null
  if (event.operationType === 'tag') {
    return tString('fileOperations.transferProgress.tagRenameSkipped', {
      count: filesSkipped,
      countText: formatInteger(filesSkipped),
    })
  }
  // A synchronize run skips for many reasons, and a file that was there already isn't one of them:
  // the total here, then a line per reason.
  if (event.operationType === 'sync') {
    return tString('fileOperations.transferTree.skippedCount', {
      count: filesSkipped,
      countText: formatInteger(filesSkipped),
    })
  }
  // Only the skips no reason explains: a link with nothing to copy never existed at the target.
  const alreadyThere = unexplainedSkips(filesSkipped, event.skipReasons)
  if (alreadyThere <= 0) return null
  return tString('fileOperations.transferProgress.doneSkipped', {
    count: alreadyThere,
    countText: formatInteger(alreadyThere),
  })
}

/** The numbers behind the size / time / speed line, by what's known. */
type DoneFigures =
  | { kind: 'rate'; bytes: number; seconds: number; bytesPerSecond: number }
  | { kind: 'size'; bytes: number }
  | { kind: 'time'; seconds: number }

export function doneFigures(event: WriteCompleteEvent, elapsedMs: number | null): DoneFigures | null {
  const bytes = event.bytesProcessed
  const timed = elapsedMs !== null && elapsedMs >= MIN_TIMED_MS
  if (bytes > 0 && timed) {
    const seconds = elapsedMs / 1_000
    return { kind: 'rate', bytes, seconds, bytesPerSecond: bytes / seconds }
  }
  if (bytes > 0) return { kind: 'size', bytes }
  if (timed) return { kind: 'time', seconds: elapsedMs / 1_000 }
  return null
}
