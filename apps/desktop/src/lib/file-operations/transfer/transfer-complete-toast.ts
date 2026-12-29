/**
 * Composes the toast shown when a copy/move/compress/trash/delete/Change attributes operation completes.
 *
 * This is the i18n pilot (the hardest existing multi-variable case): every
 * wording lives in `transfer.*` catalog keys resolved through `t()` and ICU
 * `select` + `plural`, NOT hardcoded English. The branch SHAPE matches the
 * historic composer exactly; `transfer-complete-toast.test.ts` is the parity
 * net asserting the rendered en output is byte-identical to the pre-i18n copy.
 *
 * Copy and move report what the user SELECTED at the top level, split by type:
 * "Moved 1 file and 3 folders". Interior counts never surface — moving one
 * folder with thousands of files inside still reads as one folder. When the user
 * skipped clashing files, the skipped count appears as a suffix (skips are
 * always file-level because folders always merge). When the per-type split is
 * unknown (a top-level kind probe came back partial), it falls back to the
 * file-count wording. Trash splits the same way, falling back to "items", and
 * delete keeps the historic short wording.
 *
 * Two restructurings ICU needs (raw counts alone can't express the wording):
 *  - The "N files and M folders" join omits a zero part. ICU plural branches are
 *    independent and can't see each other's emptiness, so the caller passes a
 *    `kind` discriminator (`both` | `filesOnly` | `foldersOnly`) and the message
 *    `select`s on it.
 *  - Counts are embedded as `#lib/intl`-preformatted STRINGS (`formatNumber`)
 *    passed as `*Text` params, keeping number formatting single-sourced in
 *    `#lib/intl`. The raw integer is passed alongside ONLY to drive ICU plural
 *    selection (noun + was/were), never for display.
 */

import { offersAskFinder } from '../delete/ask-finder'
import { formatNumber } from '#lib/file-explorer/selection/selection-info-utils.js'
import { formatConjunctionList, formatUnitList } from '#lib/intl/list-format.js'
import { joinSentences } from '#lib/intl/sentence-join.js'
import type { MessageKey } from '#lib/intl/keys.gen.js'
import { tString } from '#lib/intl/messages.svelte.js'
import type {
  AlreadyGone,
  AppearedDuringMove,
  AskedAboutArchive,
  AttributeSkips,
  DurabilityUnconfirmed,
  LockedKept,
  LeftOutOfArchive,
  LostMetadataClass,
  MetadataLeftBehind,
  RecoveredOriginal,
  SkipReasonCount,
  OutOfReach,
  TopLevelSkipped,
  TrashRefusedItems,
} from '#lib/ipc/bindings.js'
import type { TransferOperationType } from '#lib/file-explorer/types.js'
import type { NonErrorToastLevel } from '#lib/ui/toast/index.js'
import { askedAboutArchiveSentences } from './asked-about-archive'
import { leftOutSentences } from './compress-left-out'
import { composeExtractOutcome } from './extract-complete-toast'
import { leftOutByFilterSentences } from './left-out-by-filter'
import { lockedKeptSentences } from './locked-kept'
import { composeOutOfReachToast, countsWithinReach } from './out-of-reach-toast'
import { trashRefusedCountSentence, trashRefusedReasons } from './trash-refused-messages'
import { attributeSkipSentences, attributesOutcome } from '../attributes/attributes-outcome'
import { keptAsideLine } from './kept-aside-lines'
import { skipReasonSentences, unexplainedSkips } from './skip-reasons'
import { unlistedInArchiveSentences } from './unlisted-in-archive'
import { sourceUncheckedSentences } from './source-unchecked'

export interface TransferCompleteToastInput {
  operationType: TransferOperationType
  /** Every source file the operation considered (transferred + skipped). Mirrors the BE's `filesProcessed`. */
  filesProcessed: number
  /** Subset of `filesProcessed` that the user (or upfront policy) chose to skip via conflict resolution. */
  filesSkipped: number
  /** Top-level files the operation transferred (not interior counts). Supplied by F5/F6,
   *  drag-and-drop, and clipboard paste; omitted only when a top-level kind probe came
   *  back partial, where the composer falls back to the flattened file-count wording. */
  fileCount?: number
  /** Top-level folders the operation transferred. */
  folderCount?: number
  /** Which of those top-level items landed nothing at all, split the same way. Absent from an
   *  engine that doesn't track it, and the phrase then falls back to `fileCount`/`folderCount`
   *  as the moved counts. See the BE's `TopLevelSkipped`. */
  topLevelSkipped?: TopLevelSkipped | null
  /** The name of the one item an in-place operation started on, as a person reads it, when it
   *  started on exactly one. Change attributes names it in place of "1 item". */
  onlyName?: string
  /** The name of the archive a `copy` extracted, as a person reads it. Absent on a plain copy. */
  extractedArchive?: string
  /** What a cross-filesystem move left in the source because it never carried it: items that
   *  appeared there mid-move (a download finishing, a sync app), and originals saved over after
   *  their copy started. Absent on the ordinary move, and on every copy. Adds a sentence per kind;
   *  the move still reads as a success. */
  appearedDuringMove?: AppearedDuringMove | null
  /** What the destination couldn't store of the sources' metadata (creation dates on a server,
   *  Finder tags on a phone). Absent when nothing worth keeping stayed behind, which is the
   *  ordinary case. Adds one calm sentence naming the classes; the copy still reads as a success. */
  metadataLeftBehind?: MetadataLeftBehind | null
  /** The Locked items a move left where they were: ones the person chose to skip, and ones macOS
   *  keeps locked (no answer can move those). Absent when it left none, which is the ordinary case.
   *  Adds a sentence per kind; the move still reads as a success. */
  lockedKept?: LockedKept | null
  /** What a delete or trash found already gone and counted as done. When it's EVERY item, the
   *  completion toast stays quiet and the already-gone note (`../delete/already-gone-toast.ts`)
   *  speaks alone: "Delete complete: 0 files" would read as nothing happening. */
  alreadyGone?: AlreadyGone | null
  /** What a Change attributes run left as it was, per typed reason. Its sentences follow the
   *  count; the done state says them too, so a kept-open dialog's toast stays quiet. */
  attributeSkips?: AttributeSkips | null
  /** What a compress left out of its new archive. Adds which items, and why. */
  leftOut?: LeftOutOfArchive | null
  /** Why items were left out, counted per typed reason. Each reason's sentence takes a line of its
   *  own under the outcome; the done state says them too, so a kept-open dialog's toast stays quiet. */
  skipReasons?: SkipReasonCount[] | null
  /** What stayed behind because this computer can't look its name up. It never counts as skipped
   *  here ("already at the target" would be untrue), and a folder it kept never counts as moved:
   *  a warning of its own names it (`out-of-reach-toast.ts`). */
  outOfReach?: OutOfReach | null
  /** How a compress went on after asking about an archive Cmdr couldn't open. Adds a sentence. */
  askedAboutArchive?: AskedAboutArchive | null
  /** The entries a synchronize run kept under another name while it replaced one kind with the
   *  other. Absent when it kept none. A line each, which nothing else on screen says. */
  keptAside?: RecoveredOriginal[] | null
  /** How many files the archive the items came from still holds that no pane shows. Adds one sentence
   *  that says so and to keep the archive: whoever deletes it now loses them. */
  unlistedInArchive?: number
  /** The items came out of a disk image nobody could check for damage. Adds one sentence. */
  sourceUnchecked?: boolean
  /** How many folders a delete removed, for one that only took empty ones and so counts no files. */
  foldersRemoved?: number
  /** Every item had left while the operation waited its turn. The notice about that
   *  (`../sources-gone.svelte.ts`) is the whole story, so the completion toast stays quiet. */
  nothingLeft?: boolean
  /** How many files a copy left out because the person asked for only some. In no count above. */
  leftOutByFilter?: number
}

/**
 * Composes the copy/move/trash/delete completion toast from catalog keys.
 *
 * The sentences about the outcome run together. Each reason something was skipped takes a line
 * of its own below them (`ToastItem` stacks a string's lines), so six at once still read as a short
 * list, ❌ never as one paragraph.
 */
export function composeTransferCompleteToast(input: TransferCompleteToastInput): string {
  const unlisted = [
    ...unlistedInArchiveSentences(input.unlistedInArchive),
    ...sourceUncheckedSentences(input.sourceUnchecked),
  ]
  // A synchronize's outcome ends without a period, so no sentence can follow it on its line.
  const ownLine = input.operationType === 'sync'
  const sentences = joinSentences([
    composeOutcome(input),
    ...(ownLine ? [] : unlisted),
    ...leftBehindInCompletion(input),
  ])
  const outcome = joinSentences([withMetadataLeftBehind(sentences, input), ...lockedKeptSentences(input.lockedKept)])
  return [
    outcome,
    ...(ownLine ? unlisted : []),
    ...leftOutByFilterSentences(input.leftOutByFilter),
    ...skipReasonSentences(input.skipReasons),
    ...(input.keptAside ?? []).map(keptAsideLine),
  ].join('\n')
}

/** The toasts a completion raises, for the started and the adopted progress dialog alike. */
export interface CompletionToastPlan {
  /** The completion toast, or `null` when a dialog kept open on its done state says it already. */
  message: string | null
  level: NonErrorToastLevel
  /** What a batch trash had to leave behind, or `null`. */
  refused: string | null
  /** A copy whose files aren't confirmed on the disk, or `null`. Raised whatever the dialog does:
   *  the done state doesn't say it. */
  durability: string | null
  /** What a "Move into the archive" delete or trash kept because it changed, or may have, since the archive
   *  was made, or `null`. Raised whatever the dialog does, for the same reason. */
  kept: string | null
  /** The items no path on this computer reaches, so they stayed where they are, or `null`. Raised
   *  whatever the dialog does: each may be the only copy. */
  outOfReach: string | null
}

/** Where a completion lands: what else on screen already says it, and what the person asked for. */
export interface CompletionToastContext {
  /** The progress dialog stays on its done state, which says the counts already. */
  keptOpen: boolean
  /** The person wants a notification when an operation finishes cleanly (`behavior.notifications.operationDone`). */
  doneToasts: boolean
}

/**
 * Plans the toasts for a completed operation. A trash the OS refused part of, or a copy whose
 * files aren't confirmed on the disk, or an archive that's missing items or still holds some nobody saw, takes the level down to
 * `warn`: nothing about any of them may read as a clean success. `info` for the all-skipped case (nothing moved; a neutral outcome),
 * `success` everywhere else, including mixed. `keptOpen`: the progress dialog stays on its done
 * state, which says the counts, the skips, and what the OS refused, so only a completion toast
 * carrying something more still speaks. `doneToasts` off (the person's "Show a notification when a
 * copy, move, or delete finishes" setting): a plain `success` says nothing either; a neutral or
 * warning outcome, or one carrying more than the counts, still speaks.
 */
export function planCompletionToasts(
  input: TransferCompleteToastInput & {
    refused?: TrashRefusedItems | null
    durabilityUnconfirmed?: DurabilityUnconfirmed | null
  },
  { keptOpen, doneToasts }: CompletionToastContext,
): CompletionToastPlan {
  const refused = composeTrashRefusedToast(input.refused)
  const durability = composeDurabilityUnconfirmedToast(input.durabilityUnconfirmed)
  const outOfReach = composeOutOfReachToast(input.operationType, input.outOfReach)
  const level = completionLevel(input, refused !== null || durability !== null || outOfReach !== null)
  const kept = composeKeptOriginalsToast(input)
  const saysOnlyCounts = !completionToastCarriesMore(input)
  const quiet =
    input.nothingLeft === true ||
    (keptOpen && saysOnlyCounts) ||
    (!doneToasts && level === 'success' && saysOnlyCounts && !saysWhatStayedOut(input)) ||
    nothingWent(input, kept, outOfReach)
  return {
    message: quiet ? null : composeTransferCompleteToast(input),
    level,
    // The done state says what stayed, but it can't offer Finder, so that toast still speaks.
    refused: keptOpen && !offersAskFinder(input.refused?.finderMayTrash) ? null : refused,
    durability,
    kept,
    outOfReach,
  }
}

/** `warn` for an ending that mustn't read as a clean success, `info` when every item was skipped or
 *  something is under a new name. */
function completionLevel(input: TransferCompleteToastInput, somethingUnsettled: boolean): NonErrorToastLevel {
  if (somethingUnsettled || leftOutSentences(input.leftOut).length > 0) return 'warn'
  if (unlistedInArchiveSentences(input.unlistedInArchive).length > 0) return 'warn'
  // Theirs to know, and no news of a problem: they said yes to it.
  if (input.askedAboutArchive) return 'info'
  if ((input.keptAside?.length ?? 0) > 0 || input.sourceUnchecked) return 'info'
  const { filesSkipped } = countsWithinReach(input)
  const didNothing = itemsDone(input) === 0 && (input.foldersRemoved ?? 0) === 0
  const stayedOut = filesSkipped + (input.leftOutByFilter ?? 0)
  return didNothing && (stayedOut > 0 || input.extractedArchive !== undefined) ? 'info' : 'success'
}

/** How many items the operation carried out: what it settled, less what it left out. */
export function itemsDone(
  input: Pick<TransferCompleteToastInput, 'filesProcessed' | 'filesSkipped' | 'outOfReach'>,
): number {
  const { filesProcessed, filesSkipped } = countsWithinReach(input)
  return Math.max(0, filesProcessed - filesSkipped)
}

/** Whether the toast has a sentence on why something was skipped, or on what a copy's filter left out. */
function saysWhatStayedOut(
  input: Pick<TransferCompleteToastInput, 'attributeSkips' | 'lockedKept' | 'skipReasons' | 'leftOutByFilter'>,
): boolean {
  return (
    leftOutByFilterSentences(input.leftOutByFilter).length > 0 ||
    attributeSkipSentences(input.attributeSkips).length > 0 ||
    lockedKeptSentences(input.lockedKept).length > 0 ||
    skipReasonSentences(input.skipReasons).length > 0
  )
}

/** A "Move into the archive" delete that kept originals which changed, or may have, since the
 *  archive was made, or wear tags or other details it can't hold (`crates/cmdr-operations/src/delete/packed_sweep.rs`).
 *  A trash fills this in only for what nothing could vouch for, or when the archive isn't there as it was made;
 *  one that kept a changed file is no news (`packed_trash.rs`). */
function composeKeptOriginalsToast(
  input: Pick<TransferCompleteToastInput, 'operationType' | 'appearedDuringMove'>,
): string | null {
  if (!saysWhatStayedApart(input.operationType)) return null
  // Every original stayed, whatever became of each, so the archive is the whole story.
  if (input.appearedDuringMove?.archiveUnconfirmed) return tString('fileOperations.compressMove.keptNotConfirmed')
  const sentences = leftBehindSentences(input.appearedDuringMove)
  return sentences.length > 0 ? joinSentences(sentences) : null
}

/** Whether the count would be a zero another toast explains: every item stayed, was out of reach,
 *  or was already gone. */
function nothingWent(
  input: Pick<
    TransferCompleteToastInput,
    | 'operationType'
    | 'filesProcessed'
    | 'filesSkipped'
    | 'alreadyGone'
    | 'outOfReach'
    | 'keptAside'
    | 'topLevelSkipped'
    | 'skipReasons'
    | 'leftOutByFilter'
  >,
  kept: string | null,
  outOfReach: string | null,
): boolean {
  // The completion toast is the only one that says where a part was kept.
  if ((input.keptAside?.length ?? 0) > 0) return false
  // Nor does anything else say why an item was left out.
  if (skipReasonSentences(input.skipReasons).length > 0 || (input.leftOutByFilter ?? 0) > 0) return false
  const nothingDone = itemsDone(input) === 0
  return (
    (kept !== null && nothingDone) ||
    // Everything a "Move into the archive" trash was given changed since, so all of it stays.
    (input.operationType === 'trash' && nothingDone && hasSkippedTopLevel(input.topLevelSkipped)) ||
    (outOfReach !== null && countsWithinReach(input).filesProcessed === 0) ||
    everyItemWasAlreadyGone(input.alreadyGone)
  )
}

/** A delete or trash that found every one of its items already gone: nothing left for it to do. */
function everyItemWasAlreadyGone(alreadyGone: AlreadyGone | null | undefined): boolean {
  return alreadyGone !== null && alreadyGone !== undefined && alreadyGone.itemCount >= alreadyGone.totalCount
}

/**
 * Whether the completion toast says more than the counts: what a move left in the source, what
 * the destination couldn't store, an entry under a new name, or files an archive still holds. A
 * progress dialog kept open on its done
 * state says the counts and the skips, never these, so a toast carrying one still has to speak.
 */
function completionToastCarriesMore(
  input: Pick<
    TransferCompleteToastInput,
    | 'operationType'
    | 'appearedDuringMove'
    | 'metadataLeftBehind'
    | 'keptAside'
    | 'unlistedInArchive'
    | 'sourceUnchecked'
  >,
): boolean {
  const { metadataLeftBehind } = input
  return (
    (input.keptAside?.length ?? 0) > 0 ||
    input.sourceUnchecked === true ||
    leftBehindInCompletion(input).length > 0 ||
    unlistedInArchiveSentences(input.unlistedInArchive).length > 0 ||
    (metadataLeftBehind?.classes.length ?? 0) > 0
  )
}

/** The catalog name of each metadata class, as it reads inside the note's list. */
const METADATA_CLASS_KEYS: Record<LostMetadataClass, MessageKey> = {
  creationDates: 'transfer.metadataClass.creationDates',
  permissions: 'transfer.metadataClass.permissions',
  lockedAndHidden: 'transfer.metadataClass.lockedAndHidden',
  extendedAttributes: 'transfer.metadataClass.extendedAttributes',
  folderDates: 'transfer.metadataClass.folderDates',
  alternateStreams: 'transfer.metadataClass.alternateStreams',
}

/**
 * Appends the note about what the destination couldn't store, when it couldn't store something
 * a source item had (`crates/cmdr-operations/src/transfer/volume/DETAILS.md` §
 * "Copies keep the source's metadata"). Names
 * the classes in the backend's order and never the counts: the log carries those.
 *
 * ❗ A move has a sentence of its own: its originals are gone, so "stayed behind" would send the
 * person looking for their tags in the old place.
 */
function withMetadataLeftBehind(
  toast: string,
  { operationType, metadataLeftBehind: left }: Pick<TransferCompleteToastInput, 'operationType' | 'metadataLeftBehind'>,
): string {
  if (!left || left.classes.length === 0) return toast
  const classes = formatConjunctionList(left.classes.map((lost) => tString(METADATA_CLASS_KEYS[lost.class])))
  const key = operationType === 'move' ? 'transfer.metadataLeftBehindAfterMove' : 'transfer.metadataLeftBehind'
  return `${toast} ${tString(key, { classes })}`
}

/**
 * The warning beside a trash that took some items and was refused the rest.
 * `null` when nothing was refused, which is the ordinary ending.
 *
 * It rides in a toast of its own rather than as a clause on the completion
 * sentence: the two carry different weight (one offers Undo, this one is a
 * warning), and the completion sentences carry no terminal punctuation to
 * append to, which no locale would agree on anyway.
 *
 * A batch refused for several reasons says each one's sentence.
 *
 * A batch where EVERY item was refused never reaches here — that one fails
 * outright and the error dialog says so.
 */
export function composeTrashRefusedToast(refused: TrashRefusedItems | null | undefined): string | null {
  if (!refused || refused.itemCount <= 0) return null
  return joinSentences(
    trashRefusedReasons(refused).map(({ reason, itemCount }) => trashRefusedCountSentence(reason, itemCount)),
  )
}

/**
 * The warning beside a copy whose closing flush couldn't confirm its files are on the disk:
 * every file landed, but a power loss or an unplugged drive could still take them. `null` when
 * the flush confirmed everything, which is the ordinary ending. Its own toast, like the trash
 * refusal: the completion sentence stays true, and this one is read on its own.
 */
export function composeDurabilityUnconfirmedToast(
  unconfirmed: DurabilityUnconfirmed | null | undefined,
): string | null {
  if (!unconfirmed) return null
  return unconfirmed.volumeName
    ? tString('transfer.durabilityUnconfirmed', { volumeName: unconfirmed.volumeName })
    : tString('transfer.durabilityUnconfirmedUnnamed')
}

/** The completion's own sentences about what stayed. A delete or trash says them in a toast of its own
 *  (`composeKeptOriginalsToast`), so its completion is counts alone. */
function leftBehindInCompletion(
  input: Pick<TransferCompleteToastInput, 'operationType' | 'appearedDuringMove'>,
): string[] {
  return saysWhatStayedApart(input.operationType) ? [] : leftBehindSentences(input.appearedDuringMove)
}

/** Whether what stayed gets a toast of its own beside the count. */
function saysWhatStayedApart(operationType: TransferOperationType): boolean {
  return operationType === 'delete' || operationType === 'trash'
}

/** What a move left in the source, a sentence per kind: what appeared there, what changed, what may have, then
 *  what the archive or the destination's drive can't hold all of. */
function leftBehindSentences(left: AppearedDuringMove | null | undefined): string[] {
  if (!left) return []
  const where = { scope: left.folderCount > 1 ? 'manyFolders' : 'oneFolder', folderName: left.folderName }
  const sentences: string[] = []
  if (left.itemCount > 0) {
    sentences.push(
      tString('transfer.appearedDuringMove', {
        ...where,
        countText: formatNumber(left.itemCount),
        count: left.itemCount,
      }),
    )
  }
  if (left.changedCount > 0) {
    sentences.push(
      tString('transfer.changedDuringMove', {
        ...where,
        countText: formatNumber(left.changedCount),
        count: left.changedCount,
      }),
    )
  }
  if (left.unprovenCount > 0) {
    sentences.push(
      tString('transfer.unprovenDuringMove', {
        ...where,
        countText: formatNumber(left.unprovenCount),
        count: left.unprovenCount,
      }),
    )
  }
  if (left.notHeldCount > 0) {
    sentences.push(
      tString('transfer.notHeldByArchive', {
        ...where,
        countText: formatNumber(left.notHeldCount),
        count: left.notHeldCount,
      }),
    )
  }
  if (left.streamsKeptCount > 0) {
    sentences.push(
      tString('transfer.notHeldByDrive', {
        ...where,
        countText: formatNumber(left.streamsKeptCount),
        count: left.streamsKeptCount,
      }),
    )
  }
  return sentences
}

/** Compress's sentences: the items packed, split by kind when both counts are known, then what the
 *  archive is missing, then how it went on after a question about the archive. */
function composeCompressOutcome({
  fileCount,
  folderCount,
  filesProcessed,
  filesSkipped,
  topLevelSkipped,
  leftOut,
  askedAboutArchive,
}: TransferCompleteToastInput): string {
  const packed = Math.max(0, filesProcessed - filesSkipped)
  const missing = leftOutSentences(leftOut)
  const asked = askedAboutArchiveSentences(askedAboutArchive)
  if (fileCount !== undefined && folderCount !== undefined && canSplit(fileCount, folderCount, topLevelSkipped)) {
    const unknown = topLevelSkipped?.kindUnknown ?? 0
    const phrase = describeCounts(
      fileCount - (topLevelSkipped?.files ?? 0) - (folderCount === 0 ? unknown : 0),
      folderCount - (topLevelSkipped?.folders ?? 0) - (folderCount === 0 ? 0 : unknown),
    )
    if (phrase !== null) return joinSentences([tString('transfer.compress.split', { phrase }), ...missing, ...asked])
    // Everything picked was left out: that's the whole story.
    if (missing.length > 0) return joinSentences([...missing, ...asked])
  }
  return joinSentences([
    tString('transfer.compress.fileOnly', { countText: formatNumber(packed), count: packed }),
    ...missing,
    ...asked,
  ])
}

/** Trash's sentence: "1 file and 1 folder" when Cmdr can tell which of them went. */
function composeTrashOutcome({
  fileCount,
  folderCount,
  filesProcessed,
  filesSkipped,
  topLevelSkipped,
}: TransferCompleteToastInput): string {
  const trashed = Math.max(0, filesProcessed - filesSkipped)
  if (trashed === 0 && filesSkipped > 0) return nothingLanded('trash')
  const phrase = trashedPhrase(trashed, fileCount, folderCount, topLevelSkipped)
  return phrase === null
    ? tString('transfer.trash', { countText: formatNumber(trashed), count: trashed })
    : tString('transfer.trashSplit', { phrase })
}

/**
 * The files and folders among `trashed` top-level items, as a phrase. `null` when that isn't known:
 * no counts, a mix the OS refused part of, or a picked item that stayed (`packed_trash.rs`), whose
 * parts are among the `trashed`.
 */
export function trashedPhrase(
  trashed: number,
  fileCount: number | undefined,
  folderCount: number | undefined,
  topLevelSkipped: TopLevelSkipped | null | undefined,
): string | null {
  if (hasSkippedTopLevel(topLevelSkipped)) return null
  if (fileCount === undefined || folderCount === undefined || trashed > fileCount + folderCount) return null
  if (folderCount === 0) return describeCounts(trashed, 0)
  if (fileCount === 0) return describeCounts(0, trashed)
  return trashed === fileCount + folderCount ? describeCounts(fileCount, folderCount) : null
}

/** Whether nothing at all came of one of the picked items. */
export function hasSkippedTopLevel(skipped: TopLevelSkipped | null | undefined): boolean {
  return skipped ? skipped.files + skipped.folders + skipped.kindUnknown > 0 : false
}

/** What a delete that only took empty folders says it did. */
export function deletedFolders(count: number): string {
  return tString('transfer.deleteFolders', { count, countText: formatNumber(count) })
}

/** A delete's sentence. One that only took empty folders counts those: it has no files to name. */
function composeDeleteOutcome({
  filesProcessed,
  filesSkipped,
  foldersRemoved = 0,
}: TransferCompleteToastInput): string {
  const deleted = Math.max(0, filesProcessed - filesSkipped)
  if (deleted === 0 && foldersRemoved > 0) return deletedFolders(foldersRemoved)
  if (deleted === 0 && filesSkipped > 0) return nothingLanded('delete')
  return tString('transfer.delete', { countText: formatNumber(deleted), count: deleted })
}

/**
 * A synchronize run copies and deletes both ways, and a zip edit rewrites one file: neither is the copy or
 * move the other wordings know, and neither skips only what's "already at the target". The total
 * stands here, and each reason's own line follows it.
 */
function composeRunOutcome(type: 'sync' | 'archive_edit', filesProcessed: number, filesSkipped: number): string {
  const count = Math.max(0, filesProcessed - filesSkipped)
  const done = tString('fileOperations.transferProgress.titleDone', { type, count, countText: formatNumber(count) })
  if (filesSkipped <= 0) return done
  const skipped = tString('fileOperations.transferTree.skippedCount', {
    count: filesSkipped,
    countText: formatNumber(filesSkipped),
  })
  return formatUnitList([done, skipped])
}

/** A tag renamed in place: the items it changed, then the ones it couldn't read. */
function composeTagOutcome(filesProcessed: number, filesSkipped: number): string {
  const changed = Math.max(0, filesProcessed - filesSkipped)
  const done = tString('fileOperations.transferProgress.titleDoneTagRename', {
    count: changed,
    countText: formatNumber(changed),
  })
  if (filesSkipped <= 0) return done
  const skipped = tString('fileOperations.transferProgress.tagRenameSkipped', {
    count: filesSkipped,
    countText: formatNumber(filesSkipped),
  })
  return joinSentences([done, skipped])
}

/** The outcome sentence itself: what went, and what was skipped on the way. */
function composeOutcome(all: TransferCompleteToastInput): string {
  const input = { ...all, ...countsWithinReach(all) }
  const { operationType, filesProcessed, filesSkipped } = input

  if (operationType === 'tag') return composeTagOutcome(filesProcessed, filesSkipped)

  // Items changed in place, folders included, then why any stayed as they were: never the
  // copy/move verb the fall-through below would pick ("Moved 3 files").
  if (operationType === 'attributes') {
    return attributesOutcome({
      filesProcessed,
      filesSkipped,
      attributeSkips: input.attributeSkips,
      onlyName: input.onlyName,
    })
  }

  if (operationType === 'trash') {
    return composeTrashOutcome(input)
  }
  if (operationType === 'delete') return composeDeleteOutcome(input)
  // Compress packs sources into ONE new archive, so it gets its own dedicated wording
  // rather than the copy/move "Copied/Moved" verb select.
  if (operationType === 'compress') return composeCompressOutcome(input)

  if (operationType === 'sync' || operationType === 'archive_edit') {
    return composeRunOutcome(operationType, filesProcessed, filesSkipped)
  }

  if (input.extractedArchive !== undefined) {
    return composeExtractOutcome({
      archiveName: input.extractedArchive,
      landed: itemsDone(all),
      alreadyThere: unexplainedSkips(filesSkipped, input.skipReasons),
      foundNothing: all.filesProcessed === 0 && (input.unlistedInArchive ?? 0) === 0,
    })
  }

  return composeTransferOutcome(input)
}

/** A copy's or a move's outcome, by the items the person picked where that split is known.
 *
 *  Its own wordings call a skipped file one that's "already at the target", so they take only the
 *  skips no reason explains: a link with nothing to copy is nowhere near the target, and its
 *  sentence follows on a line of its own. */
function composeTransferOutcome(input: TransferCompleteToastInput): string {
  const { operationType, fileCount, folderCount, topLevelSkipped } = input
  const filesSkipped = unexplainedSkips(input.filesSkipped, input.skipReasons)
  const filesProcessed = input.filesProcessed - (input.filesSkipped - filesSkipped)
  if (filesProcessed === 0 && input.filesProcessed > 0) return nothingLanded(operationType)
  const verb = verbParam(operationType)
  const leftSomeOut = (input.leftOutByFilter ?? 0) > 0
  /** File counts alone. A filter that left out every file did what it was asked: that's no "0 files". */
  const fileOnly = () =>
    leftSomeOut && filesProcessed === 0
      ? nothingLanded(operationType)
      : composeFileOnlyToast(operationType, filesProcessed, filesSkipped)
  // Picked files a filter left out are in no count but `topLevelSkipped`: without it, the pick can't be split.
  const splitIsKnown = !leftSomeOut || Boolean(topLevelSkipped) || fileCount === 0

  // Selection split: report the top-level items the user picked, so each count
  // is reduced by the skips of ITS OWN kind.
  //
  // ❗ `filesSkipped` cannot do that job: it counts LEAVES, nested ones
  // included. Subtracting it from `fileCount` holds only while every skip is a
  // top-level file; once a folder's child can be skipped, a Skip-All over
  // `readme.txt` + `docs/` reads "Copied 1 folder, skipped 3 files" — the two
  // skipped children ate the top-level file that did copy. So an engine that
  // knows reports `topLevelSkipped`, and each count is reduced by its own kind.
  //
  // The fallback is that same old heuristic, kept deliberately: an engine that
  // doesn't report (in-archive, a same-volume rename) is one whose skips ARE top-level
  // files today, so it keeps the wording it has rather than silently switching
  // to "nothing was skipped".
  if (
    splitIsKnown &&
    fileCount !== undefined &&
    folderCount !== undefined &&
    canSplit(fileCount, folderCount, topLevelSkipped)
  ) {
    const phrase = describeCounts(
      topLevelFilesDone(fileCount, folderCount, filesSkipped, topLevelSkipped),
      topLevelFoldersDone(folderCount, topLevelSkipped) - (input.outOfReach?.foldersKept ?? 0),
    )

    if (phrase === null) {
      // Nothing landed at all: every selected item was skipped. The flat
      // wording is the only one that can say that without naming a count of
      // zero, so it takes over.
      return fileOnly()
    }

    if (filesSkipped === 0) {
      return tString('transfer.split.clean', { verb, phrase })
    }
    return tString('transfer.split.skipped', {
      verb,
      phrase,
      skippedText: formatNumber(filesSkipped),
      skipped: filesSkipped,
    })
  }

  // Fallback (clipboard paste): no selection split available, report file counts.
  return fileOnly()
}

/** Whether each kind's count can be told: an item that left before anyone looked was a file or a folder,
 *  and only a selection of one kind says which. A folder that something in it kept is still there, so it
 *  isn't one that moved, and what did move is its files. */
function canSplit(fileCount: number, folderCount: number, skipped: TopLevelSkipped | null | undefined): boolean {
  if ((skipped?.foldersKept ?? 0) > 0) return false
  return (skipped?.kindUnknown ?? 0) === 0 || fileCount === 0 || folderCount === 0
}

/** The picked files that went. An item of unknown kind was a file where no folder was picked. */
function topLevelFilesDone(
  fileCount: number,
  folderCount: number,
  filesSkipped: number,
  skipped: TopLevelSkipped | null | undefined,
): number {
  const unknownFiles = folderCount === 0 ? (skipped?.kindUnknown ?? 0) : 0
  return fileCount - (skipped?.files ?? filesSkipped) - unknownFiles
}

/** The picked folders that went. An item of unknown kind was a folder where any folder was picked:
 *  `canSplit` already turned away a mixed selection. */
function topLevelFoldersDone(folderCount: number, skipped: TopLevelSkipped | null | undefined): number {
  const unknownFolders = folderCount === 0 ? 0 : (skipped?.kindUnknown ?? 0)
  return folderCount - (skipped?.folders ?? 0) - unknownFolders
}

/** "Nothing copied": every item was left out for a reason its own sentence says. */
function nothingLanded(type: TransferOperationType): string {
  return tString('fileOperations.transferProgress.titleDone', { type, count: 0, countText: formatNumber(0) })
}

/** `'copy'` stays `'copy'`; everything else maps to the `other` (move) ICU branch. */
function verbParam(operationType: TransferOperationType): string {
  return operationType === 'copy' ? 'copy' : 'move'
}

/**
 * Builds the "N files and M folders" phrase via the `kind`-discriminated ICU
 * message, omitting any zero part. Returns `null` when both counts are zero.
 */
function describeCounts(files: number, folders: number): string | null {
  if (files <= 0 && folders <= 0) return null
  const kind = files > 0 && folders > 0 ? 'both' : folders > 0 ? 'foldersOnly' : 'filesOnly'
  return tString('transfer.movedPhrase', {
    kind,
    filesText: formatNumber(files),
    files,
    foldersText: formatNumber(folders),
    folders,
  })
}

/** The file-count-only wording (clipboard paste + the all-skipped collapse). */
function composeFileOnlyToast(
  operationType: TransferOperationType,
  filesProcessed: number,
  filesSkipped: number,
): string {
  const transferred = filesProcessed - filesSkipped
  const verb = verbParam(operationType)

  // All transferred, none skipped.
  if (filesSkipped === 0) {
    return tString('transfer.fileOnly.allDone', {
      verb,
      transferredText: formatNumber(transferred),
      transferred,
    })
  }

  // Nothing transferred, all skipped.
  if (transferred === 0) {
    if (filesSkipped === 1) {
      return tString('transfer.fileOnly.allSkippedSingle', { verb })
    }
    return tString('transfer.fileOnly.allSkippedMany', {
      verb,
      skippedText: formatNumber(filesSkipped),
      skipped: filesSkipped,
    })
  }

  // Mixed: some transferred, some skipped.
  if (operationType === 'copy') {
    return tString('transfer.fileOnly.mixedCopy', {
      transferredText: formatNumber(transferred),
      skippedText: formatNumber(filesSkipped),
      processedText: formatNumber(filesProcessed),
      processed: filesProcessed,
    })
  }
  return tString('transfer.fileOnly.mixedMove', {
    transferredText: formatNumber(transferred),
    skippedText: formatNumber(filesSkipped),
    skipped: filesSkipped,
  })
}
