/**
 * What the progress dialog's done state says about a finished operation: its
 * title, the size / time / average-speed line, and the skipped line. Pure, so
 * the wording rules are pinned without rendering. The figures line holds
 * numbers, not text: the dialog renders sizes and rates through `<Size>` the way
 * every other readout does (`#lib/units`).
 */

import type { WriteCompleteEvent } from '#lib/ipc/bindings.js'
import type { TransferOperationType } from '#lib/file-explorer/types.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { formatInteger } from '#lib/intl/number-format.js'
import { joinSentences } from '#lib/intl/sentence-join.js'
import { attributeSkipSentences } from '../attributes/attributes-outcome'
import { askedAboutArchiveSentences } from './asked-about-archive'
import { leftOutSentences } from './compress-left-out'
import { trashedPhrase } from './transfer-complete-toast'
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
  { fileCount, folderCount }: { fileCount?: number; folderCount?: number } = {},
): string {
  const { filesProcessed, filesSkipped } = countsWithinReach(event)
  if (operationType === 'trash') {
    const phrase = trashedPhrase(filesProcessed, fileCount, folderCount, event.topLevelSkipped)
    if (phrase !== null) return tString('transfer.trashSplit', { phrase })
  }
  // A compress counts what it packed; what it left out was never among it.
  const skipped = operationType === 'compress' ? 0 : filesSkipped
  const count = Math.max(0, filesProcessed - skipped)
  if (operationType === 'tag') {
    return tString('fileOperations.transferProgress.titleDoneTagRename', { count, countText: formatInteger(count) })
  }
  return tString('fileOperations.transferProgress.titleDone', {
    type: operationType,
    count,
    countText: formatInteger(count),
  })
}

/** What was left out, a line each: "Skipped 12 files that already existed", then a counted sentence
 *  per reason the engine gave. Empty with nothing skipped. A Change attributes run says why its
 *  items stayed on one line (it has no "already existed"), and a compress which items its archive
 *  is missing, and how it went on after asking about an archive Cmdr can't open. */
export function doneSkippedLines(event: WriteCompleteEvent): string[] {
  if (event.operationType === 'attributes') {
    const sentences = attributeSkipSentences(event.attributeSkips)
    return sentences.length > 0 ? [joinSentences(sentences)] : []
  }
  if (event.operationType === 'compress') {
    const sentences = [...leftOutSentences(event.leftOut), ...askedAboutArchiveSentences(event.askedAboutArchive)]
    return sentences.length > 0 ? [joinSentences(sentences)] : []
  }
  const counted = countedSkips(event)
  return [...(counted === null ? [] : [counted]), ...skipReasonSentences(event.skipReasons)]
}

/** The skips' own count line, or `null` when there are none to count there. */
function countedSkips(event: WriteCompleteEvent): string | null {
  if (event.filesSkipped <= 0) return null
  // What couldn't be reached was never there already: the warning toast says it (`out-of-reach-toast.ts`).
  const { filesSkipped } = countsWithinReach(event)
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
