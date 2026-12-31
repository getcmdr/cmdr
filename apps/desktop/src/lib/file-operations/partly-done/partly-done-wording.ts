/**
 * What the app says about a copy or move that left files behind: one place for the summary, the
 * queue row, the notice, and the operation log, so the four can't word one job differently.
 */

import type {
  NotTransferred,
  NotTransferredReason,
  OperationSnapshot,
  RetryOf,
  TransferTally,
  WriteCompleteEvent,
} from '#lib/ipc/bindings.js'
import type { MessageKey } from '#lib/intl/keys.gen.js'
import { formatInteger } from '#lib/intl/number-format.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { itemsDone } from '../transfer/transfer-complete-toast'

/** The numbers and names a job is worded from. */
export interface PartlyDoneFacts {
  isMove: boolean
  total: number
  done: number
  /** How many couldn't go. */
  left: number
  /** A move only: copied, with the original in its old place still. */
  inBoth: number
  /** Set on a Retry: the job it took the rest of. */
  retryOf: RetryOf | null
}

export function factsOfEvent(event: WriteCompleteEvent, retryOf: RetryOf | null): PartlyDoneFacts {
  return {
    isMove: event.operationType === 'move',
    total: event.filesProcessed,
    // ❗ The backend's own numbers, as the row has them: a file whose original stayed too isn't "now only" there.
    done: event.notTransferred?.tally?.done ?? itemsDone(event),
    left: event.notTransferred?.files ?? 0,
    inBoth: filesInBothPlaces(event.notTransferred?.tally, event.operationType === 'move'),
    retryOf,
  }
}

/** How many files a move left in both places. A move brings a file before and leaves its original: were that gone
 *  too, the rest of it wouldn't have found the file. So one that an earlier run brought is in both as well. */
function filesInBothPlaces(tally: TransferTally | null | undefined, isMove: boolean): number {
  return isMove && tally ? tally.inBothPlaces + tally.broughtBefore : 0
}

/** The facts of a row the queue keeps, or `null` when its numbers aren't known (or it isn't one). */
export function factsOfRow(snapshot: OperationSnapshot): PartlyDoneFacts | null {
  const list = snapshot.notTransferred
  const tally = list?.tally
  if (!list || !tally) return null
  return {
    isMove: snapshot.operationType === 'move',
    total: tally.total,
    done: tally.done,
    left: list.files,
    inBoth: filesInBothPlaces(tally, snapshot.operationType === 'move'),
    retryOf: list.retryOf ?? null,
  }
}

const REASON: Record<NotTransferredReason, { label: MessageKey; hint: MessageKey }> = {
  sourceGone: {
    label: 'fileOperations.partlyDone.reason.sourceGone',
    hint: 'fileOperations.partlyDone.hint.sourceGone',
  },
  sourceDamaged: {
    label: 'fileOperations.partlyDone.reason.sourceDamaged',
    hint: 'fileOperations.partlyDone.hint.sourceDamaged',
  },
  permissionDenied: {
    label: 'fileOperations.partlyDone.reason.permissionDenied',
    hint: 'fileOperations.partlyDone.hint.permissionDenied',
  },
  locked: { label: 'fileOperations.partlyDone.reason.locked', hint: 'fileOperations.partlyDone.hint.locked' },
  inUse: { label: 'fileOperations.partlyDone.reason.inUse', hint: 'fileOperations.partlyDone.hint.inUse' },
  nameTooLong: {
    label: 'fileOperations.partlyDone.reason.nameTooLong',
    hint: 'fileOperations.partlyDone.hint.nameTooLong',
  },
  nameRefused: {
    label: 'fileOperations.partlyDone.reason.nameRefused',
    hint: 'fileOperations.partlyDone.hint.nameRefused',
  },
  placeTaken: {
    label: 'fileOperations.partlyDone.reason.placeTaken',
    hint: 'fileOperations.partlyDone.hint.placeTaken',
  },
  cantTellIfSameFile: {
    label: 'fileOperations.partlyDone.reason.cantTellIfSameFile',
    hint: 'fileOperations.partlyDone.hint.cantTellIfSameFile',
  },
  sourceChanged: {
    label: 'fileOperations.partlyDone.reason.sourceChanged',
    hint: 'fileOperations.partlyDone.hint.sourceChanged',
  },
  inColdStorage: {
    label: 'fileOperations.partlyDone.reason.inColdStorage',
    hint: 'fileOperations.partlyDone.hint.inColdStorage',
  },
  linkRefused: {
    label: 'fileOperations.partlyDone.reason.linkRefused',
    hint: 'fileOperations.partlyDone.hint.linkRefused',
  },
  linkNotHeld: {
    label: 'fileOperations.partlyDone.reason.linkNotHeld',
    hint: 'fileOperations.partlyDone.hint.linkNotHeld',
  },
  linkLoop: { label: 'fileOperations.partlyDone.reason.linkLoop', hint: 'fileOperations.partlyDone.hint.linkLoop' },
  damagedInArchive: {
    label: 'fileOperations.partlyDone.reason.damagedInArchive',
    hint: 'fileOperations.partlyDone.hint.damagedInArchive',
  },
  folderGone: {
    label: 'fileOperations.partlyDone.reason.folderGone',
    hint: 'fileOperations.partlyDone.hint.folderGone',
  },
  other: { label: 'fileOperations.partlyDone.reason.other', hint: 'fileOperations.partlyDone.hint.other' },
}

export function reasonLabel(reason: NotTransferredReason): string {
  return tString(REASON[reason].label)
}

/** What a person can do about it. */
export function reasonHint(reason: NotTransferredReason): string {
  return tString(REASON[reason].hint)
}

/** The same for the operation log, which has no Retry to speak of. */
const LOG_HINT: Record<NotTransferredReason, MessageKey> = {
  sourceGone: 'fileOperations.partlyDone.logHint.sourceGone',
  sourceDamaged: 'fileOperations.partlyDone.logHint.sourceDamaged',
  permissionDenied: 'fileOperations.partlyDone.logHint.permissionDenied',
  locked: 'fileOperations.partlyDone.logHint.locked',
  inUse: 'fileOperations.partlyDone.logHint.inUse',
  nameTooLong: 'fileOperations.partlyDone.logHint.nameTooLong',
  nameRefused: 'fileOperations.partlyDone.logHint.nameRefused',
  placeTaken: 'fileOperations.partlyDone.logHint.placeTaken',
  // It never speaks of a Retry.
  cantTellIfSameFile: 'fileOperations.partlyDone.hint.cantTellIfSameFile',
  sourceChanged: 'fileOperations.partlyDone.logHint.sourceChanged',
  inColdStorage: 'fileOperations.partlyDone.logHint.inColdStorage',
  linkRefused: 'fileOperations.partlyDone.logHint.linkRefused',
  linkNotHeld: 'fileOperations.partlyDone.logHint.linkNotHeld',
  linkLoop: 'fileOperations.partlyDone.logHint.linkLoop',
  damagedInArchive: 'fileOperations.partlyDone.logHint.damagedInArchive',
  folderGone: 'fileOperations.partlyDone.logHint.folderGone',
  other: 'fileOperations.partlyDone.logHint.other',
}

export function reasonLogHint(reason: NotTransferredReason): string {
  return tString(LOG_HINT[reason])
}

/** The one reason, or how many there are, for a place with no room for the list. */
export function reasonsInShort(reasons: readonly { reason: NotTransferredReason }[]): string | null {
  if (reasons.length === 0) return null
  if (reasons.length === 1) return reasonLabel(reasons[0].reason)
  return tString('fileOperations.partlyDone.reasonsMany', { countText: formatInteger(reasons.length) })
}

const counted = (count: number) => ({ count, countText: formatInteger(count) })
const outOf = (done: number, total: number) => ({
  doneText: formatInteger(done),
  total,
  totalText: formatInteger(total),
})

/** "Copied 696 of 700 files": the count IS the title. A Retry's title is about what it was to take. */
export function partlyDoneTitle({ isMove, total, done, left, retryOf }: PartlyDoneFacts): string {
  if (retryOf !== null) {
    if (left > 0) {
      const key = isMove ? 'fileOperations.partlyDone.titleStillMoved' : 'fileOperations.partlyDone.titleStillCopied'
      return tString(key, counted(left))
    }
    const key = isMove ? 'fileOperations.partlyDone.titleRestMoved' : 'fileOperations.partlyDone.titleRestCopied'
    // A Retry can also skip one that got there meanwhile, so it says what it copied only when that's all.
    if (done === total) return tString(key, counted(done))
  }
  if (done === 0) {
    const key = isMove ? 'fileOperations.partlyDone.titleNoneMoved' : 'fileOperations.partlyDone.titleNoneCopied'
    return tString(key, { total, totalText: formatInteger(total) })
  }
  return tString(
    isMove ? 'fileOperations.partlyDone.titleMoved' : 'fileOperations.partlyDone.titleCopied',
    outOf(done, total),
  )
}

/** "Moved 333 of 1,000 files, 334 in both places": a stopped move's row, whose rest would take those too. */
export function stoppedTitle(facts: PartlyDoneFacts): string {
  const { done, total, inBoth } = facts
  // A stopped Retry of one is its own job in the list, so its row counts its own files.
  if (inBoth === 0) return partlyDoneTitle({ ...facts, retryOf: null })
  const bothText = formatInteger(inBoth)
  return tString('fileOperations.partlyDone.titleMovedBoth', { ...outOf(done, total), bothText })
}

/** "4 files couldn't be copied." A move says where they are. */
export function leftSentence(facts: Pick<PartlyDoneFacts, 'isMove' | 'left'>, sourceName: string): string {
  return facts.isMove
    ? tString('fileOperations.partlyDone.leftMoved', { ...counted(facts.left), folder: sourceName })
    : tString('fileOperations.partlyDone.leftCopied', counted(facts.left))
}

/** The sentences under the title: what stayed, and where the rest is. */
export function partlyDoneSentences(facts: PartlyDoneFacts, names: { source: string; destination: string }): string[] {
  const { isMove, total, done, left, retryOf } = facts
  const folder = names.destination
  if (retryOf !== null) {
    const now = retryOf.done + done
    const totalText = formatInteger(retryOf.total)
    if (now >= retryOf.total) {
      return [tString('fileOperations.partlyDone.wholeAll', { total: retryOf.total, totalText, folder })]
    }
    // With nothing there yet, the title and the list have said it all.
    if (now === 0) return [tString('fileOperations.partlyDone.nothingAdded', { folder })]
    const some = tString('fileOperations.partlyDone.wholeSome', { doneText: formatInteger(now), totalText, folder })
    if (left === 0 || done === 0) return [some]
    return [
      tString(
        isMove ? 'fileOperations.partlyDone.retryMoved' : 'fileOperations.partlyDone.retryCopied',
        outOf(done, total),
      ),
      some,
    ]
  }
  const stayed = leftSentence(facts, names.source)
  if (done === 0) return [stayed, tString('fileOperations.partlyDone.nothingAdded', { folder })]
  const rest = isMove
    ? tString('fileOperations.partlyDone.restMoved', { ...counted(done), folder })
    : tString('fileOperations.partlyDone.restCopied', { folder })
  return [stayed, rest]
}

/** The line under the bars while a job goes on without some files, or `null` while it has them all. */
export function leftBehindSoFar(isMove: boolean, files: number): string | null {
  if (files <= 0) return null
  return tString(
    isMove ? 'fileOperations.partlyDone.runningMoved' : 'fileOperations.partlyDone.runningCopied',
    counted(files),
  )
}

/** One line of a stopped job's numbers. `key` has a `<strong>` tag around its first words. */
export interface TallyLine {
  id: Exclude<keyof TransferTally, 'total' | 'bytes' | 'goesOn' | 'elapsedMs'>
  count: number
  key: MessageKey
  folder: string
  /** The button that a line speaks of. */
  button?: string
}

/** What the lines about files that failed or are in doubt need to know of them. */
type TalliedList = Pick<NotTransferred, 'reasons' | 'notSure'>

/** What the numbers alone don't say. */
export interface TallyDetails {
  /** "Move the rest" is there, and compares the files in both places. */
  finishesBoth?: boolean
  /** `null` until the queue has the job's row: then no line says more than the numbers do. */
  list?: TalliedList | null
}

/** ❗ "Each for a reason of its own" only where the reasons differ. */
function failedKey(isMove: boolean, reasons: TalliedList['reasons'] | undefined): MessageKey {
  const reasonsDiffer = (reasons?.length ?? 0) > 1
  if (isMove) {
    return reasonsDiffer
      ? 'fileOperations.partlyDone.tallyLeftMoved'
      : 'fileOperations.partlyDone.tallyLeftMovedOneReason'
  }
  return reasonsDiffer
    ? 'fileOperations.partlyDone.tallyLeftCopied'
    : 'fileOperations.partlyDone.tallyLeftCopiedOneReason'
}

/** A folder is only ever in doubt over its rename, so nothing of it was on its way. */
function notSureKey(notSure: NonNullable<TalliedList['notSure']>): MessageKey {
  const onlyFolders = notSure.length > 0 && notSure.every(({ isFolder }) => isFolder)
  return onlyFolders ? 'fileOperations.partlyDone.tallyNotSureFolder' : 'fileOperations.partlyDone.tallyNotSure'
}

function notReachedKey(isMove: boolean): MessageKey {
  return isMove ? 'fileOperations.partlyDone.tallyNotReachedMoved' : 'fileOperations.partlyDone.tallyNotReachedCopied'
}

/** Whether a stopped job had got anywhere: "Copy the rest" would otherwise be the whole. ❗ The rest of a stopped one
 *  always has, in the run before it. */
export function gotAnywhere(tally: TransferTally | null | undefined): tally is TransferTally {
  if (tally === null || tally === undefined) return false
  return tally.notReached < tally.total || (tally.goesOn === true && tally.total > 0)
}

/**
 * Whether a job that had got anywhere has a file left to do, as the backend's `TransferTally::stopped_midway` counts:
 * for a move that's also one in both places, and ❌ never one that an answer or a rule left out.
 */
export function hasRest(tally: TransferTally | null | undefined, isMove: boolean): boolean {
  if (!gotAnywhere(tally)) return false
  return tally.done + tally.skipped + (isMove ? 0 : tally.broughtBefore) < tally.total
}

/**
 * What became of every file of a job that stopped, a line per outcome that has any. ❗ The numbers add
 * up to the whole job, as the backend's tally does. `null` when nothing had happened yet: then the job
 * stopped before it began, and "Copy the rest" would be the whole.
 */
export function tallyLines(
  tally: TransferTally | null | undefined,
  isMove: boolean,
  names: { source: string; destination: string },
  { finishesBoth = false, list = null }: TallyDetails = {},
): TallyLine[] | null {
  if (!gotAnywhere(tally)) return null
  const { source, destination } = names
  // For a move, "already there" is only half of it, and both lines say one thing.
  const broughtBefore = isMove ? 0 : tally.broughtBefore
  const inBothPlaces = isMove ? filesInBothPlaces(tally, isMove) : tally.inBothPlaces
  const lines: TallyLine[] = [
    {
      id: 'done',
      count: tally.done,
      key: isMove ? 'fileOperations.partlyDone.tallyMoved' : 'fileOperations.partlyDone.tallyCopied',
      folder: destination,
    },
    {
      id: 'inBothPlaces',
      count: inBothPlaces,
      key: finishesBoth ? 'fileOperations.partlyDone.tallyBothCompares' : 'fileOperations.partlyDone.tallyBoth',
      folder: source,
      ...(finishesBoth && { button: tString('fileOperations.partlyDone.moveRest') }),
    },
    {
      id: 'notSure',
      count: tally.notSure,
      key: notSureKey(list?.notSure ?? []),
      folder: destination,
    },
    {
      id: 'notTransferred',
      count: tally.notTransferred,
      key: failedKey(isMove, list?.reasons),
      folder: source,
    },
    {
      id: 'broughtBefore',
      count: broughtBefore,
      key: 'fileOperations.partlyDone.tallyBroughtBefore',
      folder: destination,
    },
    { id: 'skipped', count: tally.skipped, key: 'fileOperations.partlyDone.tallySkipped', folder: source },
    {
      id: 'notReached',
      count: tally.notReached,
      key: notReachedKey(isMove),
      folder: source,
    },
  ]
  return lines.filter(({ count }) => count > 0)
}
