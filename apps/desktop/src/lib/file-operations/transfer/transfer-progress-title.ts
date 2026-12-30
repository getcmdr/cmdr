/**
 * The progress dialog's title: what the operation is doing NOW. The order of the arms is the
 * decision, since several can hold at once; each says what it outranks and why.
 */
import type { TransferOperationType, WriteOperationPhase } from '#lib/file-explorer/types.js'
import type { WriteCompleteEvent } from '#lib/tauri-commands/index.js'
import type { OpKind, RetryOf, WriteOperationType } from '#lib/ipc/bindings.js'
import type { MessageKey } from '#lib/intl/keys.gen.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { formatInteger } from '#lib/intl/number-format.js'
import { isRemovingOriginals } from '../op-kind'
import { reversalTitleKey, windDownVariant, type RollbackConfirmVariant } from '../reversal-wording'
import { conflictTitle } from './transfer-dialog-utils'
import { doneTitle } from './transfer-done-summary'
import { factsOfEvent, partlyDoneTitle } from '../partly-done/partly-done-wording'

export interface ProgressTitleState {
  operationType: TransferOperationType
  /** What an edit of a zip does to its entries, where the dialog knows. */
  zipEdit: WriteOperationType | null
  opKind: OpKind
  phase: WriteOperationPhase | null
  filesTotal: number
  /** The completion of a finished operation the dialog stays open on. */
  finished: WriteCompleteEvent | null
  /** Set on a Retry of what another job left behind. */
  retryOf: RetryOf | null
  /** The top-level files and folders the person picked, where the dialog knows them. */
  selection: { fileCount?: number; folderCount?: number }
  /** A copy that extracts an archive. */
  extracts: boolean
  /** Set when the operation IS a reversal, to what it undoes. */
  reversal: RollbackConfirmVariant | null
  /** An in-flight operation cleaning up after itself. */
  isRollingBack: boolean
  /** A cancel under way, and whether it's taking its time. */
  cancelling: 'underWay' | 'slow' | null
  conflict: Parameters<typeof conflictTitle>[0] | null
  isPaused: boolean
  isStarting: boolean
  /** What an archive's own phase is called, or `null` outside one. */
  archivePhaseText: string | null
}

/** Title for the scanning phase: names the upcoming action so the user
 *  knows why we're walking the tree, not just "scanning for fun". */
const SCAN_TITLE: Record<TransferOperationType, MessageKey> = {
  copy: 'fileOperations.transferProgress.scanTitleCopy',
  move: 'fileOperations.transferProgress.scanTitleMove',
  delete: 'fileOperations.transferProgress.scanTitleDelete',
  trash: 'fileOperations.transferProgress.scanTitleTrash',
  compress: 'fileOperations.transferProgress.scanTitleCompress',
  sync: 'fileOperations.transferProgress.scanTitleSync',
  attributes: 'fileOperations.transferProgress.scanTitleAttributes',
  tag: 'fileOperations.transferProgress.scanTitleTag',
  // The backend says "archive edit" for a copy into a zip and a move alike, so the title says neither.
  archive_edit: 'fileOperations.transferProgress.scanTitleArchiveEdit',
}

export function progressTitle(state: ProgressTitleState): string {
  const { operationType, phase, filesTotal, finished, selection, extracts, reversal } = state
  // What it DID, past tense: the done state outranks every phase.
  if (finished !== null && (finished.notTransferred || state.retryOf !== null)) {
    return partlyDoneTitle(factsOfEvent(finished, state.retryOf))
  }
  if (finished !== null) return doneTitle(operationType, finished, { ...selection, extracted: extracts })
  // Named by what the reversal DOES, with the scope the journal
  // already counted, so the title agrees with the confirmation the
  // user answered a moment ago, or by the check of a compress's
  // originals while that runs. It outranks every phase below: a
  // reversal reports no other, and it has no scan.
  if (reversal !== null) {
    return tString(reversalTitleKey(reversal, phase), { count: filesTotal, countText: formatInteger(filesTotal) })
  }
  // What the cleanup does to the files: removes a copy's, carries back a move's, or a
  // folder's that a synchronize run didn't get to replace.
  if (state.isRollingBack) return tString(reversalTitleKey(windDownVariant(operationType), phase))
  if (state.cancelling === 'slow') return tString('fileOperations.transferProgress.titleCancellingSlow')
  if (state.cancelling !== null) return tString('fileOperations.transferProgress.titleCancelling')
  if (state.conflict) return conflictTitle(state.conflict)
  return movingTitle(state)
}

/** The title while the work goes ahead: nothing being undone, cancelled, or asked. */
function movingTitle({ operationType, opKind, phase, extracts, ...state }: ProgressTitleState): string {
  // Before scanning, not after: a paused scan is stopped, so
  // "Scanning to copy..." over it would describe a walk that isn't
  // walking.
  if (state.isPaused) return tString('fileOperations.transferProgress.titlePaused')
  if (state.isStarting) return tString('fileOperations.transferProgress.titleStarting')
  // After cancelling and rolling back, not before: the phase stays
  // `scanning` while a cancel issued mid-count winds down, and the
  // title has to name what the dialog is doing NOW.
  if (phase === 'scanning') return tString(SCAN_TITLE[operationType])
  if (state.archivePhaseText !== null) return state.archivePhaseText
  if (phase === 'flushing') return tString('fileOperations.transferProgress.titleFlushing')
  // The start's one check of the selection (`crates/cmdr-operations/src/preflight.rs`),
  // with its own bar: n of the selected items.
  if (phase === 'preparing') return tString('fileOperations.transferProgress.titlePreparing')
  // The closing stage of a move that copies first: the files are all at
  // the destination and the originals are going. It has its own bar
  // (over the top-level sources), so leaving the title on "Moving..."
  // would be the one phase whose name says nothing about what the
  // numbers under it are counting.
  if (isRemovingOriginals(opKind, phase)) return tString('fileOperations.transferProgress.titleRemovingOriginals')
  if (operationType === 'tag') return tString('fileOperations.transferProgress.titleActiveTagRename')
  // The queue row's own words: `titleActive` knows no archive edit, and its fallback says "Moving to trash".
  if (operationType === 'archive_edit') return tString('queue.row.label', { type: state.zipEdit ?? operationType })
  if (state.retryOf !== null && state.filesTotal > 0) {
    const count = state.filesTotal
    return tString('fileOperations.partlyDone.titleRetrying', { count, countText: formatInteger(count) })
  }
  if (extracts) return tString('fileOperations.extract.titleActive')
  return tString('fileOperations.transferProgress.titleActive', { gerund: operationType })
}
