/**
 * What a finished operation leaves on screen: the log line, the completion sentence, and the
 * follow-up toasts (Undo, "Ask Finder to delete", what stayed behind). The words themselves are
 * planned in `#lib/file-operations/transfer/transfer-complete-toast`; this raises them, for the
 * progress dialog's completion and a background job's alike.
 */

import { addToast, type NonErrorToastLevel } from '#lib/ui/toast/index.js'
import { getSetting } from '#lib/settings/index.js'
import { dismissQueueHandoffToast } from '#lib/file-operations/queue/queue-handoff-toast.js'
import { OUT_OF_REACH_TOAST } from '#lib/file-operations/transfer/out-of-reach-toast.js'
import {
  hasSkippedTopLevel,
  itemsDone,
  planCompletionToasts,
} from '#lib/file-operations/transfer/transfer-complete-toast.js'
import TrashCompleteToastContent from '#lib/file-operations/delete/TrashCompleteToastContent.svelte'
import { raiseTrashRefusedToast } from '#lib/file-operations/delete/trash-refused-toast.js'
import AttributesCompleteToastContent from '#lib/file-operations/attributes/AttributesCompleteToastContent.svelte'
import { leftBesidesUndated } from '#lib/file-operations/undated-originals-said.js'
import { attributesCompleteToastId } from '#lib/file-operations/attributes/attributes-undo.js'
import { raiseMayBeDeletedToast } from '#lib/file-operations/delete/may-be-deleted-toast.js'
import { maybeShowAlreadyGoneToast } from '#lib/file-operations/delete/already-gone-toast.js'
import { isOperationLogRecording } from '#lib/operation-log/recording.js'
import {
  rememberTrashForUndo,
  trashCompleteToastId,
  type TrashedItems,
} from '#lib/file-operations/delete/trash-undo.js'
import { getAppLogger } from '#lib/logging/logger.js'
import type { TrashRefusedItems } from '#lib/ipc/bindings.js'
import { formatByteSize } from '#lib/units/index.js'
import { pluralize } from '#lib/utils/pluralize.js'
import { shownName } from '#lib/path/escape.js'
import { lastName } from '#lib/path/grammar.js'
import { transferOpLabel } from '../file-operations/transfer-op-label'
import { KEPT_ORIGINALS_TOAST } from '../file-operations/compress-move-sources'
import { extractedArchiveName } from '../file-operations/extract-starts'
import type { TransferOperationType } from '../../types'
import type {
  CompletionView,
  DialogStateDeps,
  TransferCompletePayload,
  TransferProgressPropsData,
} from './dialog-props'

const log = getAppLogger('fileExplorer')

export interface CompletionAnnouncerDeps extends Pick<DialogStateDeps, 'getFocusedPaneRef' | 'getExplorer'> {
  /** The partly refused trash's "Ask Finder to delete", or `null` where it has nothing to offer. */
  askFinderAction: (
    props: TransferProgressPropsData | null,
    refused: TrashRefusedItems | null | undefined,
  ) => (() => void) | null
}

export function createCompletionAnnouncer(deps: CompletionAnnouncerDeps) {
  /**
   * What a finished operation leaves on screen.
   *
   * The completion sentence always, and — for a batch trash the OS refused part
   * of — a second, `warn`-level toast naming what stayed behind. Two toasts
   * rather than one clause, because the completion carries Undo and this one
   * carries a warning, and they're read (and dismissed) separately.
   *
   * A trash gets the Undo / "Go to trash" toast and a longer beat to reach them
   * (hovering pauses the timer, so the number is only the window in which the
   * pointer has to arrive). Both actions need the journaled operation, so a trash
   * that somehow has no id falls back to the plain toast rather than offering
   * buttons that would do nothing. The trash also becomes what Edit > Undo trash
   * reverses, for keyboard users and for after the toast has gone. 7s elsewhere: the default 4s reads as a
   * flicker for anyone still parsing a mixed sentence's second clause.
   */
  function raiseCompletionToasts(
    op: TransferOperationType,
    settledOperationId: string | null,
    // `null` when a progress dialog kept open on its done state already says it.
    message: string | null,
    level: NonErrorToastLevel,
    refusedMessage: string | null,
    durabilityMessage: string | null,
    keptMessage: string | null,
    sourceFolderPath: string | undefined,
    trashed: TrashedItems,
    askFinder: (() => void) | null = null,
  ): void {
    // A job that ran in the background still has "Sent to the background" up,
    // stale now: this toast takes its place (a no-op for a foreground one).
    if (settledOperationId) dismissQueueHandoffToast(settledOperationId)
    raiseOutcomeToast(op, settledOperationId, message, level, sourceFolderPath, trashed)
    // Last, so it lands newest.
    if (refusedMessage !== null) raiseTrashRefusedToast(refusedMessage, askFinder)
    // Stays until closed: the files landed, but they may not survive the drive going away, and
    // that's worth reading in full.
    if (durabilityMessage !== null) {
      addToast(durabilityMessage, { level: 'warn', dismissal: 'persistent' })
    }
    if (keptMessage !== null) addToast(keptMessage, KEPT_ORIGINALS_TOAST)
  }

  /** The outcome's own toast: a trash's and an attributes change's carry Undo, any other is plain. */
  function raiseOutcomeToast(
    op: TransferOperationType,
    settledOperationId: string | null,
    message: string | null,
    level: NonErrorToastLevel,
    sourceFolderPath: string | undefined,
    trashed: TrashedItems,
  ): void {
    if (op === 'trash' && settledOperationId) {
      // With the operation log off, the trash was never journaled: no Undo, and nothing for Edit > Undo trash.
      // Nor one that found every item already gone: it moved nothing.
      const undoable = isOperationLogRecording() && trashed.canBePutBack && trashed.itemCount > 0
      if (undoable) rememberTrashForUndo(settledOperationId, trashed)
      if (message !== null) {
        addToast(TrashCompleteToastContent, {
          id: trashCompleteToastId(settledOperationId),
          level,
          timeoutMs: 10000,
          props: {
            message,
            operationId: settledOperationId,
            // Only used when the journal recorded no in-trash location, to pick
            // WHICH volume's trash to open. The focused pane is the honest
            // stand-in for a birth context that went missing: it's the pane the
            // trash was started from.
            sourceFolderPath: sourceFolderPath ?? deps.getFocusedPaneRef()?.getCurrentPath() ?? '',
            explorer: deps.getExplorer(),
            undoable,
          },
        })
      }
    } else if (op === 'attributes' && settledOperationId && message !== null) {
      // Undo on the toast, as a trash has: the run is reversible, and History is far away.
      addToast(AttributesCompleteToastContent, {
        id: attributesCompleteToastId(settledOperationId),
        level,
        timeoutMs: 10000,
        props: {
          message,
          operationId: settledOperationId,
          undoable: isOperationLogRecording() && trashed.itemCount > 0,
        },
      })
    } else if (message !== null) {
      addToast(message, { level, timeoutMs: 7000 })
    }
  }

  /** Logs a finished operation and raises what it leaves on screen, for the
   *  progress dialog's completion and a background trash's alike. */
  function announceCompletion(
    props: TransferProgressPropsData | null,
    {
      filesProcessed,
      filesSkipped,
      bytesProcessed,
      appearedDuringMove,
      topLevelSkipped,
      refused,
      mayBeDeleted,
      metadataLeftBehind,
      lockedKept,
      durabilityUnconfirmed,
      alreadyGone,
      attributeSkips,
      leftOut,
      skipReasons,
      outOfReach,
      askedAboutArchive,
      keptAside,
      unlistedInArchive,
      sourceUnchecked,
      foldersRemoved,
      nothingLeft,
      leftOutByFilter,
    }: TransferCompletePayload,
    settledOperationId: string | null,
    view: CompletionView = { keptOpen: false },
  ): void {
    const op = props?.operationType ?? 'copy'
    // ❌ No search-snapshot purge here. A dialog knows what the operation was
    // ASKED to do, which is the wrong input: it misses a skip, misses a cancel,
    // and isn't available at all to a window watching an operation it never
    // started. `#lib/search/snapshot-purge.ts` reads the per-path outcome
    // stream instead, for every window and every ending.
    log.info('{op} complete: {filesProcessed} {filesNoun} ({filesSkipped} skipped, {refusedCount} refused, {bytes})', {
      op: transferOpLabel(op),
      filesProcessed,
      filesNoun: pluralize(filesProcessed, 'file'),
      filesSkipped,
      refusedCount: refused?.itemCount ?? 0,
      bytes: formatByteSize(bytesProcessed),
    })
    // Top-level counts for the per-type split ("Moved 1 file and 3 folders").
    // F5/F6, drag-and-drop, and clipboard paste all supply these now; absent
    // only when a kind probe came back partial → composer falls back. A trash
    // the OS refused part of still ends as a completion, so without its own
    // warning it said "Moved 1 file to trash" in success green and the item
    // still in the pane went unmentioned (`planCompletionToasts`).
    const plan = planCompletionToasts(
      {
        operationType: op,
        filesProcessed,
        filesSkipped,
        fileCount: props?.fileCount,
        folderCount: props?.folderCount,
        appearedDuringMove: leftBesidesUndated(appearedDuringMove),
        topLevelSkipped,
        metadataLeftBehind,
        lockedKept,
        refused,
        durabilityUnconfirmed,
        alreadyGone,
        attributeSkips,
        leftOut,
        skipReasons,
        outOfReach,
        askedAboutArchive,
        keptAside,
        unlistedInArchive,
        sourceUnchecked,
        foldersRemoved,
        nothingLeft,
        leftOutByFilter,
        extractedArchive: extractedArchiveName(props),
        onlyName: props?.sourcePaths.length === 1 ? shownName(lastName(props.sourcePaths[0])) : undefined,
      },
      { keptOpen: view.keptOpen, doneToasts: getSetting('behavior.notifications.operationDone') },
    )
    raiseCompletionToasts(
      op,
      settledOperationId,
      plan.message,
      plan.level,
      plan.refused,
      plan.durability,
      plan.kept,
      props?.sourceFolderPath,
      {
        // A picked item that stayed went in part at most, so none of them names what went.
        sourcePaths: hasSkippedTopLevel(topLevelSkipped) ? [] : (props?.sourcePaths ?? []),
        itemCount: itemsDone({ filesProcessed, filesSkipped, outOfReach }),
        // With an item nobody can find, the operation log can't undo the trash either.
        canBePutBack: mayBeDeleted === null,
      },
      deps.askFinderAction(props, refused),
    )
    if (plan.outOfReach !== null) addToast(plan.outOfReach, OUT_OF_REACH_TOAST)
    // Last, so it lands newest: the items a delete or trash found already gone.
    maybeShowAlreadyGoneToast(alreadyGone)
    raiseMayBeDeletedToast(mayBeDeleted)
  }

  return { announceCompletion }
}
