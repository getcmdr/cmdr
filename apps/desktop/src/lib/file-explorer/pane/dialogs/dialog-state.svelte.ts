/**
 * Every dialog `DualPaneExplorer` can put on screen, and what each one does when
 * it settles.
 *
 * This module owns BIRTH CONTEXT: the operation this window started, the paths
 * it started with, and the pane work that follows from them. The three pieces it
 * composes each own one thing it deliberately cannot:
 *
 * - `transfer-pane-effects.ts`: everything a settled transfer does to the panes.
 * - `adopted-operation.svelte.ts`: the progress dialog's other arm, an operation
 *   this window only watches. It is built WITHOUT the pane effects and without
 *   any way to write birth context — see its module doc for why that is the one
 *   hazard in this feature.
 * - `unlock-flow.svelte.ts`: the password prompt and its two flows.
 * - `background-operations.svelte.ts`: operations running with NO progress
 *   dialog, started there by F2 or sent there by Queue. It holds its own birth
 *   context and hands it back here for the two follow-ups that need a dialog: a
 *   refused start's error dialog and an archive-password prompt.
 *
 * Shapes live in `dialog-props.ts`; the architecture is `DETAILS.md` § "Birth
 * context".
 */

import { onDirectoryDiff, findFileIndex } from '#lib/tauri-commands/index.js'
import { dismissFailedOperation, releasePromiseDrop } from '#lib/tauri-commands/index.js'
import {
  getForegroundFailureId,
  getForegroundOperationId,
  setForegroundFailureId,
} from '#lib/file-operations/foreground-operation.svelte.js'
import { addToast, type NonErrorToastLevel } from '#lib/ui/toast/index.js'
import { getSetting } from '#lib/settings/index.js'
import { dismissQueueHandoffToast } from '#lib/file-operations/queue/queue-handoff-toast.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { OUT_OF_REACH_TOAST } from '#lib/file-operations/transfer/out-of-reach-toast.js'
import {
  hasSkippedTopLevel,
  itemsDone,
  planCompletionToasts,
} from '#lib/file-operations/transfer/transfer-complete-toast.js'
import TrashCompleteToastContent from '#lib/file-operations/delete/TrashCompleteToastContent.svelte'
import { raiseTrashRefusedToast } from '#lib/file-operations/delete/trash-refused-toast.js'
import { offersAskFinder } from '#lib/file-operations/delete/ask-finder.js'
import AttributesCompleteToastContent from '#lib/file-operations/attributes/AttributesCompleteToastContent.svelte'
import { attributesCompleteToastId } from '#lib/file-operations/attributes/attributes-undo.js'
import { raiseMayBeDeletedToast } from '#lib/file-operations/delete/may-be-deleted-toast.js'
import { maybeShowAlreadyGoneToast } from '#lib/file-operations/delete/already-gone-toast.js'
import type { HiddenLinksDoubt } from '#lib/file-operations/delete/delete-scan-state.svelte.js'
import { deleteItemCount } from '#lib/file-operations/delete/delete-dialog-utils.js'
import { isOperationLogRecording } from '#lib/operation-log/recording.js'
import {
  rememberTrashForUndo,
  trashCompleteToastId,
  type TrashedItems,
} from '#lib/file-operations/delete/trash-undo.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { moveCursorToNewFolder } from '#lib/file-operations/mkdir/new-folder-operations.js'
import { pathCrossesArchiveBoundary } from '../volume/archive-paths'
import { transferOpLabel } from '../file-operations/transfer-op-label'
import { createTransferPaneEffects } from '../file-operations/transfer-pane-effects'
import { createAdoptedOperation } from '../file-operations/adopted-operation.svelte'
import { createUnlockFlow, containerName } from './unlock-flow.svelte'
import { createAttributesDialog } from './attributes-dialog.svelte'
import { createTagEditorSlots, type TagEditorOpening } from './tag-editor-slots.svelte'
import { createTagFilterSlot } from './tag-filter-slot.svelte'
import {
  createBackgroundOperations,
  type ArchiveNeedsPasswordError,
} from '../file-operations/background-operations.svelte'
import { createWhenDialogsClear } from './when-dialogs-clear.svelte'
import { createProgrammaticConfirm } from './programmatic-confirm'
import { skippedDeleteConfirmation, skippedTransferConfirmation } from './confirmation-skip'
import { applyTrashPreference } from './trash-preference'
import { getVolumes } from '#lib/stores/volume-store.svelte.js'
import { openRenameOnDuplicate } from '../file-operations/duplicate-rename'
import type { TransferDialogPropsData } from '../file-operations/transfer-operations'
import { renameInSourcePane } from '../file-operations/rename-in-place'
import {
  KEPT_ORIGINALS_TOAST,
  keptOriginalsMessage,
  removeCompressedSources,
} from '../file-operations/compress-move-sources'
import { cloudOnlineOnlyRouting } from '../file-operations/cloud-trash-routing'
import { statPathsKinds } from '#lib/tauri-commands/index.js'
import type { TransferOperationType, WriteOperationError } from '../../types'
import type {
  AdoptedOperationData,
  AlertDialogPropsData,
  AttributesDialogPropsData,
  DeleteDialogPropsData,
  DialogStateDeps,
  ConfirmOrigin,
  ForegroundOperationVerdict,
  NewFileDialogPropsData,
  NewFolderDialogPropsData,
  OperationStartVerdict,
  TransferCompletePayload,
  CompletionView,
  TransferConfirmPayload,
  TransferErrorPropsData,
  TransferProgressPropsData,
  BrowseUnlockRequest,
  ConfirmedDialog,
} from './dialog-props'
import { connectDirectly } from '../../network/direct-connect'
import type { ProgressAtStop } from '#lib/tauri-commands/index.js'
import type { AttributeChangeRequest, TagRenameRequest, TrashRefusedItems } from '#lib/ipc/bindings.js'
import { isAnySoftDialogOpen } from '#lib/ui/open-dialogs.svelte.js'
import { announceOperationBlocked } from '../file-operations/operation-start-gate'
import { extractedArchiveName, extractLandedNothing, startsFor } from '../file-operations/extract-starts'
import type { SoftDialogId } from '#lib/ui/dialog-registry.js'
import { formatByteSize } from '#lib/units/index.js'
import { pluralize } from '#lib/utils/pluralize.js'
import { shownName } from '#lib/path/escape.js'
import { joinPath, lastName, parentOrRoot } from '#lib/path/grammar.js'
import { DEFAULT_VOLUME_ID } from '#lib/tauri-commands/storage.js'

const log = getAppLogger('fileExplorer')

/**
 * The birth context a Retry dispatches: the same sources, destination, and
 * conflict policy, as a NEW operation.
 *
 * Three fields can't carry over. `previewId`: the backend refuses a second claim
 * on one preview. `preKnownConflicts`: the failed run may have landed files, so
 * the old pre-flight's list is stale, and the backend finds conflicts itself
 * without one. `mcpRequestId` and `initiator`: the click is the user's, and an
 * MCP round-trip that already got its answer mustn't get a second one.
 *
 * `null` for a password-protected compress: the password is never kept for a
 * second run, and a retry without it would quietly write an UNPROTECTED zip. So
 * the error dialog offers no Retry; the person starts it again and types it again.
 */
export function retryPropsFrom(props: TransferProgressPropsData): TransferProgressPropsData | null {
  if (holdsCompressPassword(props)) return null
  return {
    ...props,
    previewId: null,
    preKnownConflicts: undefined,
    warnedOfLostStreams: undefined,
    mcpRequestId: undefined,
    initiator: 'user',
  }
}

/** A trash of `paths` (the items a cloud drive refused) allowed to ask Finder, from the props of
 *  the trash that was refused: same pane and folder, none of its per-item sizes or counts. */
export function askFinderPropsFrom(props: TransferProgressPropsData, paths: string[]): TransferProgressPropsData {
  return {
    ...props,
    operationType: 'trash',
    sourcePaths: paths,
    previewId: null,
    itemSizes: undefined,
    fileCount: undefined,
    folderCount: undefined,
    mcpRequestId: undefined,
    initiator: 'user',
    askFinderToTrash: true,
  }
}

/** Whether `props` is a compress that carries a zip password (which no re-dispatch may take along). */
function holdsCompressPassword(props: TransferProgressPropsData): boolean {
  return props.operationType === 'compress' && props.compressPassword !== undefined
}

export function createDialogState(deps: DialogStateDeps) {
  // Every `*Props` slot is `$state.raw`: each is replaced whole, never mutated, and a
  // deep proxy over a 200,000-path `sourcePaths` (or `sourceItems`) proxies every entry
  // (the likely ~1.9 s before the transfer dialog painted, #1948).
  // Transfer dialog state (copy/move)
  let showTransferDialog = $state(false)
  let transferDialogProps = $state.raw<TransferDialogPropsData | null>(null)

  // The progress dialog's BIRTH slot: what this window started, and what it may
  // therefore do to its panes afterwards. The adopted slot is a different
  // module's `$state` (`adopted-operation.svelte.ts`), which is what makes it
  // impossible for an adoption to overwrite the input the archive-password
  // submit re-dispatches from — a wrong write against the user's files.
  // `DETAILS.md` § "Birth context".
  let showTransferProgressDialog = $state(false)
  let transferProgressProps = $state.raw<TransferProgressPropsData | null>(null)
  /** A finished duplicate's rename editor, held while its progress dialog stays
   *  open on the done state; opened once that closes. */
  let renameAfterDone: (() => void) | null = null

  // New folder dialog state
  let showNewFolderDialog = $state(false)
  let newFolderDialogProps = $state.raw<NewFolderDialogPropsData | null>(null)

  // New file dialog state
  let showNewFileDialog = $state(false)
  let newFileDialogProps = $state.raw<NewFileDialogPropsData | null>(null)

  // Alert dialog state
  let showAlertDialog = $state(false)
  let alertDialogProps = $state.raw<AlertDialogPropsData | null>(null)

  // Transfer error dialog state
  let showTransferErrorDialog = $state(false)
  let transferErrorProps = $state.raw<TransferErrorPropsData | null>(null)

  // Delete dialog state
  let showDeleteDialog = $state(false)
  let deleteDialogProps = $state.raw<DeleteDialogPropsData | null>(null)

  const paneEffects = createTransferPaneEffects(deps, () => transferProgressProps)

  /**
   * Whether anything is on screen. The main window shows one dialog at a time, so
   * this is what an adoption has to find empty.
   *
   * The INVENTORY is `#lib/ui/open-dialogs.svelte`, which `ModalDialog` maintains
   * from its own mount/destroy pair: exhaustive by construction, so a dialog added
   * anywhere in this window counts here without anyone remembering to say so. The
   * local flags below are not a second inventory — they close the same-tick window
   * between `show* = true` and the mount that registers it, which is when a
   * back-to-back MCP dispatch would otherwise see an empty set.
   */
  function anyDialogOpen(): boolean {
    return (
      isAnySoftDialogOpen() ||
      showTransferDialog ||
      showTransferProgressDialog ||
      showNewFolderDialog ||
      showNewFileDialog ||
      showAlertDialog ||
      showTransferErrorDialog ||
      unlockFlow.showDialog ||
      showDeleteDialog ||
      attributesDialog.props !== null ||
      tagEditor.isOpen ||
      tagFilter.opening !== null
    )
  }

  /**
   * The dialog holding the progress slot, or `null` when it's free.
   *
   * BIRTH CONTEXT is the whole test, read off the props and ❌ never off
   * `showTransferProgressDialog`. Two consequences worth stating:
   *
   * - An ADOPTED operation doesn't hold the slot. Watching someone else's
   *   operation isn't owning one: birth still wins, the adopted view goes back to
   *   the queue window it came from, and it keeps running. Pinned in
   *   `dialog-state.foreground.svelte.test.ts`.
   * - A password prompt DOES, with nothing on screen but itself: it keeps birth
   *   context alive for the submit to re-dispatch from. It gets named as the
   *   blocker, so an agent isn't told to close a dialog that isn't up.
   */
  function progressSlotHolder(): SoftDialogId | null {
    if (transferProgressProps === null) return null
    return unlockFlow.showDialog ? 'archive-password' : 'transfer-progress'
  }

  /** Refuses a start, saying so to whoever asked. The wording and the round-trip
   *  failure live in `operation-start-gate.ts`, shared with the entry-point gate. */
  function refuseOperationStart(blockedBy: SoftDialogId, mcpRequestId: string | undefined): OperationStartVerdict {
    announceOperationBlocked(blockedBy, mcpRequestId)
    return { blockedBy }
  }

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
      foldersRemoved,
      nothingLeft,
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
        appearedDuringMove,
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
        foldersRemoved,
        nothingLeft,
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
      askFinderAction(props, refused),
    )
    if (plan.outOfReach !== null) addToast(plan.outOfReach, OUT_OF_REACH_TOAST)
    // Last, so it lands newest: the items a delete or trash found already gone.
    maybeShowAlreadyGoneToast(alreadyGone)
    raiseMayBeDeletedToast(mayBeDeleted)
  }

  /** Opens the error dialog, claiming the failure so the corner chip and the
   *  failure toast stay quiet about what the user is already reading. */
  function openTransferError(
    operationType: TransferOperationType,
    error: WriteOperationError,
    failedOperationId: string | null,
    progressAtStop: ProgressAtStop | null,
    retry: TransferProgressPropsData | null = null,
  ): void {
    setForegroundFailureId(failedOperationId)
    transferErrorProps = { operationType, error, progressAtStop, retry }
    showTransferErrorDialog = true
  }

  /** Hides the error dialog and drops its retained failure from the queue: the
   *  user has read it, whether they then close it or retry. */
  function settleTransferError(): void {
    // The backend retains every failure unconditionally (it can't know a dialog
    // was up), and this is the only place that knows one was. Everything else
    // waits for an explicit Dismiss.
    const failedOperationId = getForegroundFailureId()
    if (failedOperationId !== null) {
      setForegroundFailureId(null)
      void dismissFailedOperation(failedOperationId).catch((err: unknown) => {
        // Nothing to recover: the row simply stays in the queue window, which
        // is a safe place for it to be.
        log.warn('Failed to dismiss the failed operation {operationId}: {error}', {
          operationId: failedOperationId,
          error: err,
        })
      })
    }
    showTransferErrorDialog = false
    transferErrorProps = null
  }

  /** The partly refused trash's "Ask Finder to delete", or `null` where it has nothing to offer. */
  function askFinderAction(
    props: TransferProgressPropsData | null,
    refused: TrashRefusedItems | null | undefined,
  ): (() => void) | null {
    const paths = refused?.finderMayTrash ?? []
    if (props === null || !offersAskFinder(paths)) return null
    return () => {
      askFinderAfterPartialTrash(askFinderPropsFrom(props, paths))
    }
  }

  /** "Ask Finder to delete" for a trash this window didn't start (an adopted one): no birth
   *  context to start from, so a background trash of `paths` from their own folder, which needs
   *  no progress slot and touches no birth state. */
  function askFinderWithoutBirth(paths: string[]): void {
    const folder = parentOrRoot(paths[0] ?? '/')
    askFinderAfterPartialTrash({
      operationType: 'trash',
      sourcePaths: paths,
      sourceFolderPath: folder,
      // The pane showing that folder, if one does, is the one whose rows the trash takes.
      sourcePaneSide: deps.getRightPaneRef()?.getCurrentPath() === folder ? 'right' : 'left',
      previewId: null,
      sourceVolumeId: DEFAULT_VOLUME_ID,
      initiator: 'user',
      duplicateFollowUp: 'nothing',
      startInBackground: true,
      askFinderToTrash: true,
    })
  }

  /** "Ask Finder to delete" from a partly refused trash's toast. With the progress dialog still
   *  up (kept open on its done state), it runs in the background, which needs no slot. */
  function askFinderAfterPartialTrash(props: TransferProgressPropsData): void {
    log.info('trash asked Finder from the refusal toast')
    if (props.startInBackground || progressSlotHolder() !== null) {
      void background.start({ ...props, startInBackground: true })
    } else {
      startBirthOperation(props)
    }
  }

  /** Starts `retry` as a NEW operation through the same start every operation
   *  takes, settling the failed one like a close first. */
  function startAgainFromErrorDialog(retry: TransferProgressPropsData | null, how: string): void {
    settleTransferError()
    if (retry === null) {
      deps.onRefocus()
      return
    }
    const op = retry.operationType
    if (retry.startInBackground) {
      // Started in the background, so it starts there again.
      log.info('{op} {how} from the error dialog, in the background', { op: transferOpLabel(op), how })
      void background.start(retry)
      deps.onRefocus()
    } else if (startBirthOperation(retry) === 'started') {
      log.info('{op} {how} from the error dialog', { op: transferOpLabel(op), how })
    } else {
      deps.onRefocus()
    }
  }

  const unlockFlow = createUnlockFlow({
    hasBirthContext: () => transferProgressProps !== null,
    redispatchBirthOperation: () => {
      const props = transferProgressProps
      if (!props) return
      // A fresh scan runs, so `previewId` is cleared. ⚠️ It MUST be: the retry is
      // a NEW operation, and the backend refuses a second claim on one preview,
      // so a carried-over id would silently fall back to a full re-walk.
      const retry = { ...props, previewId: null }
      if (retry.startInBackground) {
        // A background job goes back where it was: the slot only held it for
        // the prompt.
        transferProgressProps = null
        void background.start(retry)
        deps.onRefocus()
        return
      }
      transferProgressProps = retry
      paneEffects.snapshotSourcePaneSelection()
      showTransferProgressDialog = true
    },
    settleBirthOperation: () => {
      const op = transferProgressProps?.operationType ?? 'copy'
      // Both answers that end WITHOUT a retry land here: a cancel, and an MCP
      // unlock (which stores the password but deliberately starts nothing).
      log.info('{op} archive-password prompt closed with no retry', { op: transferOpLabel(op) })

      paneEffects.refreshPanesAfterTransfer()
      // A background job dropped its selection when it started; the selection
      // there now is one the person made since, and isn't this job's to clear.
      if (!transferProgressProps?.startInBackground) paneEffects.clearSourcePaneAfterTransfer()

      showTransferProgressDialog = false
      transferProgressProps = null
    },
    setProgressDialogShown: (shown) => {
      showTransferProgressDialog = shown
    },
    onRefocus: deps.onRefocus,
  })

  /**
   * A background job's late dialogs (its archive-password prompt, a refused
   * start's error dialog) wait here until nothing else is on screen. The person
   * may be in a new setup dialog by now: stacking over it would steal their keys,
   * and dropping it would lose the question. `when-dialogs-clear.svelte.ts`.
   */
  const whenDialogsClear = createWhenDialogsClear(() => anyDialogOpen() || progressSlotHolder() !== null)

  /**
   * A background job stopped for its archive's password. The prompt needs the
   * birth slot (the submit re-dispatches from it), so it borrows the slot for as
   * long as the prompt is up, with nothing mounted. It asks once the window is
   * free; held, a quiet toast says so, so the wait is never silent.
   */
  function promptBackgroundPassword(
    props: TransferProgressPropsData,
    error: ArchiveNeedsPasswordError,
    operationId: string | null,
  ): void {
    // The prompt's submit re-dispatches from `props`, which would mean keeping the zip's
    // password for it. A protected compress is never re-dispatched: say what stopped it,
    // with no Retry, and the person starts it again.
    if (holdsCompressPassword(props)) {
      log.info('{op} in the background needs an archive password; not re-dispatching a protected compress', {
        op: transferOpLabel(props.operationType),
      })
      whenDialogsClear.run(() => {
        openTransferError(props.operationType, error, operationId, null)
      })
      return
    }
    const askedNow = whenDialogsClear.run(() => {
      transferProgressProps = props
      unlockFlow.promptForTransfer({
        operationType: props.operationType,
        parentVolumeId: props.sourceVolumeId,
        path: error.path,
        container: error.container,
        wrongAttempt: error.wrongAttempt,
        operationId,
      })
    })
    if (!askedNow) {
      log.info('{op} in the background needs an archive password; asking once the open dialog closes', {
        op: transferOpLabel(props.operationType),
      })
      addToast(
        tString('fileOperations.backgroundStart.needsPasswordToast', {
          archiveName: containerName(error.container, error.path),
        }),
        { level: 'info', timeoutMs: 10000 },
      )
    }
  }

  const background = createBackgroundOperations({
    getLeftPaneRef: deps.getLeftPaneRef,
    getRightPaneRef: deps.getRightPaneRef,
    onStartRefused: (props, error) => {
      if (error.type === 'archive_needs_password') {
        promptBackgroundPassword(props, error, null)
        return
      }
      // `startTransferOperation` already logged the refusal itself, at the level
      // its kind earns; this only says where it went.
      log.info('{op} in the background was refused; showing why', { op: transferOpLabel(props.operationType) })
      // Nothing ran, so there is no retained failure to claim, and nothing to
      // refresh. The Retry starts it in the background again. Held while another
      // dialog is up, like the password prompt.
      whenDialogsClear.run(() => {
        openTransferError(props.operationType, error, null, null, retryPropsFrom(props))
      })
    },
    onNeedsPassword: promptBackgroundPassword,
    onCompleted: (props, payload, operationId) => {
      // A trash keeps its Undo toast wherever it ran: it's the safe, reversible
      // delete, and the toast is how it's reversed. Everything else finishing in
      // the background stays quiet, as a job sent off with Queue does.
      // A trash that moved nothing (every item left while it queued) has nothing to undo; the
      // sources-gone toast already says why (`#lib/file-operations/sources-gone.svelte.ts`). One that
      // kept a compress's originals because nothing could vouch for them does have to say so.
      // A compress that asked about its archive says how that ended: Cmdr can't open the new
      // archive, or it's a zip now. An extract that landed nothing says that too.
      const saysMore =
        props.operationType === 'trash'
          ? itemsDone(payload) > 0 || payload.appearedDuringMove !== null
          : payload.askedAboutArchive !== null || extractLandedNothing(props, payload)
      if (saysMore) announceCompletion(props, payload, operationId)
      afterCompress(props, payload, operationId)
    },
  })

  /**
   * "Move into the archive": once a compress COMPLETED, its originals go through
   * the ordinary delete flow, or stay with a word why (`compress-move-sources.ts`).
   * Called from both completions a birth context reaches, the progress dialog's
   * and a background job's; a cancel or an error calls nothing, so the originals stay.
   */
  function afterCompress(
    props: TransferProgressPropsData | null,
    payload: TransferCompletePayload,
    operationId: string | null,
  ): void {
    if (!props) return
    void removeCompressedSources(props, payload, operationId, {
      getVolumes,
      usesTrash: () => getSetting('fileOperations.useTrash'),
      cloudRouting: cloudOnlineOnlyRouting,
      statKinds: (paths) => statPathsKinds(paths),
      startTrash: (trash) => void background.start(trash, { keepsSelection: true }),
      // Held while the progress dialog's done state (or any dialog) is still up.
      confirmDelete: (dialog) => {
        whenDialogsClear.run(() => {
          state.showDeleteConfirmation(dialog)
        })
      },
      keptOriginals: (kept) => addToast(keptOriginalsMessage(kept), KEPT_ORIGINALS_TOAST),
    })
  }

  const adopted = createAdoptedOperation({
    hasBirthContext: () => transferProgressProps !== null,
    anyDialogOpen,
    setProgressDialogShown: (shown) => {
      showTransferProgressDialog = shown
    },
    openTransferError: (operationType, error, failedOperationId, progressAtStop) => {
      // A background job's password stop is asked by its prompt
      // (`promptBackgroundPassword`), so the view watching it through Show
      // reports nothing of its own: it's a question, not a failure.
      if (
        error.type === 'archive_needs_password' &&
        failedOperationId !== null &&
        background.watches(failedOperationId)
      ) {
        return
      }
      openTransferError(operationType, error, failedOperationId, progressAtStop)
    },
    askFinder: askFinderWithoutBirth,
    onRefocus: deps.onRefocus,
  })

  /**
   * Opens the progress dialog on an operation this window is starting. Hands any
   * adopted operation back to the queue first: birth wins over adoption, and the
   * two arms would otherwise stack.
   *
   * Refuses outright when the slot is already taken. ⚠️ This refusal has to stand
   * on its own, whatever the entry points do: the native menu is OS-side and MCP
   * is a separate actor, and neither is gated on this window's modal state. A
   * second start used to overwrite the first operation's props, so the mounted
   * dialog re-rendered against something it had never dispatched and the user got
   * no operation and no explanation.
   */
  function startBirthOperation(props: TransferProgressPropsData): OperationStartVerdict {
    const blockedBy = progressSlotHolder()
    if (blockedBy) return refuseOperationStart(blockedBy, props.mcpRequestId)

    adopted.release()
    transferProgressProps = props
    paneEffects.snapshotSourcePaneSelection()
    showTransferProgressDialog = true
    return 'started'
  }

  /** The birth context a confirmed delete or trash starts from, or `null` with
   *  no delete dialog up. An MCP `dialog_confirm`'s round-trip rides `origin`, so
   *  the start answers the agent that pressed. */
  function deleteBirthProps(
    previewId: string | null,
    operationType: 'delete' | 'trash',
    origin: ConfirmOrigin | undefined,
  ): TransferProgressPropsData | null {
    if (!deleteDialogProps) return null
    const { items, sourcePaths, itemSizes: sizes } = deleteDialogProps
    // Per-item sizes for the trash's byte progress, only when they pair with every path by position.
    const itemSizes = sizes?.length === sourcePaths.length ? sizes : undefined
    // The split the queue row names ("2 folders and 1 file"), when the counts cover every path.
    const counts =
      deleteItemCount(items) === sourcePaths.length
        ? { folderCount: items.folderCount, fileCount: items.fileCount }
        : {}
    return {
      ...counts,
      operationType,
      sourcePaths,
      sourceFolderPath: deleteDialogProps.sourceFolderPath,
      sourcePaneSide: deleteDialogProps.sourcePaneSide,
      previewId,
      sourceVolumeId: deleteDialogProps.sourceVolumeId,
      itemSizes,
      mcpRequestId: origin?.mcpRequestId,
      initiator: deleteDialogProps.initiator,
      acceptHiddenLinks: origin?.acceptHiddenLinks,
      askedIn: { kind: 'delete', props: deleteDialogProps },
      ...(deleteDialogProps.packedBy !== undefined ? { packedBy: deleteDialogProps.packedBy } : {}),
      // A delete creates nothing, so there is never a copy to name.
      duplicateFollowUp: 'nothing',
    }
  }

  /** Opens a confirmed dialog again, as it was: the person decides once more, over what Cmdr can
   *  tell now. Held while another dialog is up. ❗ Without the keys typed ahead of the first one
   *  (`pending-press-keys.ts`), or an old Enter would answer it for them. */
  function reopen(dialog: ConfirmedDialog): void {
    whenDialogsClear.run(() => {
      if (dialog.kind === 'delete') state.showDeleteConfirmation({ ...dialog.props, queuedKey: undefined })
      else state.showTransfer({ ...dialog.props, queuedKey: undefined, queuedOperations: undefined })
    })
  }

  /** Connects to the share directly, which turns its switch on: the press is the consent. The
   *  flow says itself why no connection came of it, and then nothing more happens. */
  function connectAndAskAgain(error: Pick<HiddenLinksDoubt, 'volumeId' | 'share'>, askAgain: () => void): void {
    void connectDirectly({ volumeId: error.volumeId, shareName: error.share, onConnected: askAgain })
  }

  const attributesDialog = createAttributesDialog({ startBirthOperation, onRefocus: deps.onRefocus })
  const tagEditor = createTagEditorSlots({ startBirthOperation, onRefocus: deps.onRefocus })
  const tagFilter = createTagFilterSlot({ onRefocus: deps.onRefocus })

  const programmaticConfirm = createProgrammaticConfirm({
    isTransferDialogOpen: () => showTransferDialog && transferDialogProps !== null,
    isDeleteDialogOpen: () => showDeleteDialog && deleteDialogProps !== null,
    isNewFolderDialogOpen: () => showNewFolderDialog && newFolderDialogProps !== null,
    isNewFileDialogOpen: () => showNewFileDialog && newFileDialogProps !== null,
    isArchivePasswordOpen: () => unlockFlow.showDialog,
    supplyStoredPassword: () => {
      unlockFlow.supplyStoredPassword()
    },
  })

  const state = {
    // --- Reactive getters for template binding ---
    get showTransferDialog() {
      return showTransferDialog
    },
    get transferDialogProps() {
      return transferDialogProps
    },
    get showTransferProgressDialog() {
      return showTransferProgressDialog
    },
    get transferProgressProps() {
      return transferProgressProps
    },
    get adoptedProgressProps() {
      return adopted.props
    },
    get showNewFolderDialog() {
      return showNewFolderDialog
    },
    get newFolderDialogProps() {
      return newFolderDialogProps
    },
    get showNewFileDialog() {
      return showNewFileDialog
    },
    get newFileDialogProps() {
      return newFileDialogProps
    },
    get showAlertDialog() {
      return showAlertDialog
    },
    get alertDialogProps() {
      return alertDialogProps
    },
    get showTransferErrorDialog() {
      return showTransferErrorDialog
    },
    get transferErrorProps() {
      return transferErrorProps
    },
    get showUnlockDialog() {
      return unlockFlow.showDialog
    },
    get unlockProps() {
      return unlockFlow.props
    },
    get showDeleteDialog() {
      return showDeleteDialog
    },
    get deleteDialogProps() {
      return deleteDialogProps
    },
    get attributesDialogProps() {
      return attributesDialog.props
    },
    get tagEditorProps() {
      return tagEditor.editor
    },
    get tagRenameProps() {
      return tagEditor.rename
    },
    get tagFilterProps() {
      return tagFilter.opening
    },

    // --- Methods to open dialogs (called from DualPaneExplorer) ---

    showAlert(title: string, message: string, path?: string) {
      alertDialogProps = { title, message, path }
      showAlertDialog = true
    },

    /** Says why a delete, move, or rename of the person's own home folder won't
     *  happen, IN PLACE OF its confirm dialog or the rename editor: the error
     *  dialog over the typed refusal, which no operation produced (so nothing to
     *  dismiss from the queue). `../navigate/home-folder-guard.ts`. */
    showHomeFolderRefusal(operationType: TransferOperationType, error: WriteOperationError) {
      openTransferError(operationType, error, null, null)
    },

    /** Opens the copy/move/compress confirmation, or, with confirmations skipped
     *  (`confirmation-skip.ts`), answers it the way the dialog would have. */
    showTransfer(props: TransferDialogPropsData) {
      transferDialogProps = props
      const skipped = deps.skipsConfirmations() ? skippedTransferConfirmation(props, getVolumes()) : null
      if (skipped) state.handleTransferConfirm(skipped)
      else showTransferDialog = true
    },

    /** Opens the progress dialog directly, skipping the destination picker (used by
     *  clipboard paste). Refuses, and says so, when the slot is taken. */
    startTransferProgress(props: TransferProgressPropsData): OperationStartVerdict {
      return startBirthOperation(props)
    },

    /** Shows an operation that is already running (the queue row's Show button).
     *  Refuses an occupied slot; see `adopted-operation.svelte.ts`. */
    foregroundOperation(operation: AdoptedOperationData): ForegroundOperationVerdict {
      return adopted.foregroundOperation(operation)
    },

    showNewFolder(props: NewFolderDialogPropsData) {
      newFolderDialogProps = props
      showNewFolderDialog = true
    },

    showNewFile(props: NewFileDialogPropsData) {
      newFileDialogProps = props
      showNewFileDialog = true
    },

    /** Opens the delete/trash confirmation, or, with confirmations skipped
     *  (`confirmation-skip.ts`), trashes right away. A permanent delete always asks,
     *  and with the trash turned off (`trash-preference.ts`) every delete is one. */
    showDeleteConfirmation(requested: DeleteDialogPropsData) {
      const props = applyTrashPreference(requested, getSetting('fileOperations.useTrash'))
      deleteDialogProps = props
      const skipped = deps.skipsConfirmations() ? skippedDeleteConfirmation(props) : null
      // An F2 typed while the press waited is the dialog's own F2.
      if (skipped && props.queuedKey === 'F2') state.handleTrashInBackground(skipped.previewId)
      else if (skipped) state.handleDeleteConfirm(skipped.previewId, skipped.isPermanent)
      else showDeleteDialog = true
    },

    /** Opens the tag editor popover (`tag-editor-slots.svelte.ts`). */
    showTagEditor(opening: TagEditorOpening) {
      tagEditor.showEditor(opening)
    },

    handleTagEditorClose() {
      tagEditor.closeEditor()
    },

    /** ⌘R in the tag editor: its rename dialog takes the popover's place. */
    showTagRename(tag: { name: string; color: number }) {
      tagEditor.showRename(tag)
    },

    handleTagRenameConfirm(request: TagRenameRequest, itemCount: number) {
      tagEditor.confirmRename(request, itemCount)
    },

    handleTagRenameCancel() {
      tagEditor.cancelRename()
    },

    /** Opens "Filter by tag…" (`tag-filter-slot.svelte.ts`). */
    showTagFilter: tagFilter.show,
    handleTagFilterClose: tagFilter.closeAndRefocus,

    /** Opens the Change attributes dialog (`attributes-dialog.svelte.ts`). */
    showChangeAttributes(props: AttributesDialogPropsData) {
      attributesDialog.show(props)
    },

    handleAttributesConfirm(change: AttributeChangeRequest) {
      attributesDialog.confirm(change)
    },

    handleAttributesCancel() {
      attributesDialog.cancel()
    },

    /** Raises the browse-time password prompt (a listing of a header-encrypted
     *  archive or a locked repo). No transfer operation is involved. */
    showUnlockForBrowse(info: BrowseUnlockRequest) {
      unlockFlow.promptForBrowse(info)
    },

    // --- Handler functions (passed to DialogManager) ---

    handleTransferConfirm({
      destination,
      destinationName,
      volumeId,
      previewId,
      conflictResolution,
      operationType,
      preKnownConflicts,
      osJunkFiles,
      compressPassword,
      compressEncryptFilenames,
      compressMovesSources,
      extract,
      warnedOfLostStreams,
      newName,
      renameInPlace,
      startInBackground,
      mcpRequestId,
    }: TransferConfirmPayload) {
      if (!transferDialogProps) return
      // An MCP `dialog_confirm` waits for the operation's id, so its round-trip keeps
      // a rename in place a transfer.
      if (
        renameInPlace &&
        destinationName &&
        renameInSourcePane({ ...transferDialogProps, mcpRequestId }, destinationName, deps)
      ) {
        showTransferDialog = false
        transferDialogProps = null
        return
      }

      const props: TransferProgressPropsData = {
        operationType,
        sourcePaths: transferDialogProps.sourcePaths,
        sourceFolderPath: transferDialogProps.sourceFolderPath,
        sourceDisplay: transferDialogProps.sourceDisplay,
        sourcePaneSide: transferDialogProps.direction === 'right' ? 'left' : 'right',
        destinationPath: destination,
        destinationName,
        direction: transferDialogProps.direction,
        previewId,
        sourceVolumeId: transferDialogProps.sourceVolumeId,
        destVolumeId: volumeId,
        conflictResolution,
        preKnownConflicts,
        osJunkFiles,
        // Only a compress the person protected carries one (absent key otherwise).
        ...(operationType === 'compress' && compressPassword
          ? { compressPassword, ...(compressEncryptFilenames ? { compressEncryptFilenames } : {}) }
          : {}),
        ...(operationType === 'compress' && compressMovesSources ? { compressMovesSources: true } : {}),
        ...(operationType === 'move' && warnedOfLostStreams ? { warnedOfLostStreams: true } : {}),
        fileCount: transferDialogProps.fileCount,
        folderCount: transferDialogProps.folderCount,
        mcpRequestId,
        initiator: transferDialogProps.initiator,
        duplicateFollowUp: destinationName ? 'nothing' : transferDialogProps.duplicateFollowUp,
        newName,
        askedIn: { kind: 'transfer', props: transferDialogProps },
      }

      showTransferDialog = false
      transferDialogProps = null

      const starts = startsFor(props, extract, startInBackground)
      if (starts[0].startInBackground) {
        // No progress dialog will take focus, so the pane gets it back now.
        void background.startAll(starts)
        deps.onRefocus()
        return
      }
      // A refusal takes this dialog down too (above): the user answered it, and
      // leaving it stacked over the operation it can't join would say nothing.
      // The refusal itself does the talking.
      startBirthOperation(starts[0])
    },

    handleTransferCancel() {
      // A promised drop's files go with the dialog: no copy will read them.
      const promiseDropId = transferDialogProps?.promiseDropId
      if (promiseDropId) void releasePromiseDrop(promiseDropId)
      showTransferDialog = false
      transferDialogProps = null
      deps.onRefocus()
    },

    handleDeleteConfirm(previewId: string | null, isPermanent: boolean, origin?: ConfirmOrigin) {
      const props = deleteBirthProps(previewId, isPermanent ? 'delete' : 'trash', origin)
      if (!props) return
      startBirthOperation(props)
      showDeleteDialog = false
      deleteDialogProps = null
    },

    /** The delete dialog's F2 / Background button: a TRASH with no progress
     *  dialog. It takes no mode on purpose, so a permanent delete can't be
     *  started out of sight from here, whatever the dialog sends. */
    handleTrashInBackground(previewId: string | null, origin?: ConfirmOrigin) {
      const props = deleteBirthProps(previewId, 'trash', origin)
      if (!props) return
      showDeleteDialog = false
      deleteDialogProps = null
      void background.start({ ...props, startInBackground: true })
      deps.onRefocus()
    },

    handleDeleteCancel() {
      showDeleteDialog = false
      deleteDialogProps = null
      deps.onRefocus()
    },

    /** The started operation completed. `view.keptOpen`: the dialog stays up on
     *  its done state, so the pane work runs now and the dialog (and the rename
     *  editor a duplicate ends in) wait for `handleTransferDoneClosed`. */
    handleTransferComplete(payload: TransferCompletePayload, view: CompletionView = { keptOpen: false }) {
      const props = transferProgressProps
      // Read the foreground slot NOW, while the progress dialog still holds it:
      // it releases the slot as it unmounts, below. The operation's journal is
      // where the duplicate's generated name comes from, so an id read too late
      // costs the rename editor.
      const settledOperationId = getForegroundOperationId()

      announceCompletion(props, payload, settledOperationId, view)
      afterCompress(props, payload, settledOperationId)

      paneEffects.refreshPanesAfterTransfer()
      paneEffects.clearSourcePaneAfterTransfer()

      // A duplicate the trigger asked to name ends in the inline rename editor.
      // Unawaited: it reads the journal, so it settles a round trip after
      // everything above, and it must not hold the dialog open meanwhile.
      const renameDuplicate = () =>
        void openRenameOnDuplicate({
          context: props,
          operationId: settledOperationId,
          paneRef: deps.getFocusedPaneRef(),
          showHiddenFiles: deps.getShowHiddenFiles(),
        })
      if (view.keptOpen) {
        // An editor opening under a modal would take keys the person can't see.
        renameAfterDone = renameDuplicate
        return
      }

      showTransferProgressDialog = false
      transferProgressProps = null
      deps.onRefocus()
      renameDuplicate()
    },

    /** The person closed a finished started operation's done state. */
    handleTransferDoneClosed() {
      const renameDuplicate = renameAfterDone
      renameAfterDone = null
      showTransferProgressDialog = false
      transferProgressProps = null
      deps.onRefocus()
      renameDuplicate?.()
    },

    /** The four outcomes of a dialog that ADOPTED its operation. Separate from
     *  the birth handlers, in a separate module, so their pane work is not
     *  reachable from a view that has no birth context to act on. */
    handleAdoptedComplete(payload: TransferCompletePayload, view: CompletionView = { keptOpen: false }) {
      adopted.handleComplete(payload, view)
    },

    handleAdoptedDoneClosed() {
      adopted.handleDoneClosed()
    },

    handleAdoptedCancelled(filesProcessed: number) {
      adopted.handleCancelled(filesProcessed)
    },

    handleAdoptedError(error: WriteOperationError, progressAtStop: ProgressAtStop | null) {
      adopted.handleError(error, progressAtStop)
    },

    handleAdoptedQueue() {
      adopted.handleQueue()
    },

    /** The operation was sent to the background (Queue button / F2 / auto-queue):
     *  keep it running, just close its modal. The op is now managed in the queue
     *  window. We do NOT cancel it and do NOT refresh panes here — the op is still
     *  in flight; the file watcher and the queue window cover its lifecycle. We DO
     *  drop the source-pane operation snapshot and selection, since this dialog
     *  has handed the op off and won't fire `handleTransferComplete` for it, and
     *  hand its birth context to the background watch, which raises the archive
     *  password prompt the dialog would have. */
    handleTransferQueue(operationId: string) {
      const op = transferProgressProps?.operationType ?? 'copy'
      log.info('{op} sent to the background (managed in the queue window)', { op: transferOpLabel(op) })

      if (transferProgressProps) {
        // It lives in the background now, so a password re-dispatch starts it there
        // again. ❌ Except a permanent delete: that one restarts in its dialog.
        const lives =
          transferProgressProps.operationType === 'delete'
            ? transferProgressProps
            : { ...transferProgressProps, startInBackground: true }
        background.watch(lives, operationId)
      }
      paneEffects.clearSourcePaneAfterTransfer()

      showTransferProgressDialog = false
      transferProgressProps = null
      deps.onRefocus()
    },

    handleTransferCancelled(filesProcessed: number) {
      const op = transferProgressProps?.operationType ?? 'copy'
      log.info('{op} cancelled after {filesProcessed} {filesNoun}', {
        op: transferOpLabel(op),
        filesProcessed,
        filesNoun: pluralize(filesProcessed, 'file'),
      })

      // A cancel that processed no file took nothing out of the source: no re-read there.
      paneEffects.refreshPanesAfterTransfer({ sourceUnchanged: filesProcessed === 0 })
      paneEffects.adjustSelectionAfterCancel(op)

      showTransferProgressDialog = false
      transferProgressProps = null
      deps.onRefocus()
    },

    handleTransferError(error: WriteOperationError, progressAtStop: ProgressAtStop | null) {
      const op = transferProgressProps?.operationType ?? 'copy'
      // Read the foreground slot NOW, while the progress dialog still holds it:
      // it releases the slot as it unmounts, a few lines down, and the backend's
      // retained failure row only reaches the snapshot after that. Without this
      // handover the corner chip and the failure toast would both announce a
      // failure the user is looking at in this very dialog.
      const failedOperationId = getForegroundOperationId()

      // An encrypted-archive source needs a password: intercept BEFORE the generic
      // error dialog and prompt instead. Birth context stays alive (only the
      // progress dialog unmounts) so an unlock can re-dispatch the same op and a
      // cancel can settle through the normal refresh/selection paths.
      // Not for a protected compress: the prompt's submit would re-dispatch from the
      // slot, so it would have to keep the zip's password. It falls through to the
      // error dialog instead, which offers no Retry (`retryPropsFrom`).
      if (
        error.type === 'archive_needs_password' &&
        transferProgressProps &&
        !holdsCompressPassword(transferProgressProps)
      ) {
        unlockFlow.promptForTransfer({
          operationType: op,
          parentVolumeId: transferProgressProps.sourceVolumeId,
          path: error.path,
          container: error.container,
          wrongAttempt: error.wrongAttempt,
          operationId: failedOperationId,
        })
        return
      }

      // No log line here: the progress dialog already logged this failure, at the
      // level its kind earns (`reportOutcome`, or `startTransferOperation` for a
      // refused start). A second error line used to push one expected refusal
      // over the auto-send threshold on its own (ERR-4K2HT).

      paneEffects.refreshPanesAfterTransfer()
      paneEffects.clearSourcePaneAfterTransfer()

      const retry = transferProgressProps ? retryPropsFrom(transferProgressProps) : null
      showTransferProgressDialog = false
      transferProgressProps = null

      openTransferError(op, error, failedOperationId, progressAtStop, retry)
    },

    handleUnlockSubmit(answer: { password: string; remember: boolean }) {
      unlockFlow.handleSubmit(answer)
    },

    handleUnlockCancel() {
      unlockFlow.handleCancel()
    },

    handleTransferErrorClose() {
      // The user has read this one, so the copy in the operation queue has done
      // its job: drop it.
      settleTransferError()
      deps.onRefocus()
    },

    /** The error dialog's Retry: the same operation again, through the same start
     *  every new operation takes. A new operation, so the failed one is settled
     *  like a close. */
    handleTransferErrorRetry() {
      startAgainFromErrorDialog(transferErrorProps?.retry ?? null, 'retried')
    },

    /** The error dialog's "Copy anyway" after a space shortfall: the same copy
     *  again, told to skip the free-space check. The shortfall figure is an upper
     *  bound (files already there can make the copy need less), so it's the
     *  person's call; a destination that really fills up still stops the copy. */
    handleTransferErrorCopyAnyway() {
      const retry = transferErrorProps?.retry ?? null
      startAgainFromErrorDialog(retry && { ...retry, spaceShortfall: 'proceed' }, 'started anyway')
    },

    /** The error dialog's "Go on anyway", where nobody can tell a share's links from its
     *  folders: the same operation again, which the person now knows may follow one. */
    handleTransferErrorGoOnAnyway() {
      const retry = transferErrorProps?.retry ?? null
      startAgainFromErrorDialog(retry && { ...retry, acceptHiddenLinks: true }, 'went on despite hidden links')
    },

    /** The error dialog's "Turn on direct connection" / "Connect directly": connects, then asks
     *  the question the person had confirmed again (`connectAndAskAgain`). */
    handleTransferErrorConnectDirectly() {
      const error = transferErrorProps?.error
      const retry = transferErrorProps?.retry ?? null
      if (error?.type !== 'folders_may_be_links' && error?.type !== 'link_on_mount') return
      settleTransferError()
      deps.onRefocus()
      connectAndAskAgain(error, () => {
        if (retry?.askedIn) reopen(retry.askedIn)
        // Nothing asked before this one started (a paste), so what the person pressed for is the start.
        else if (retry) startBirthOperation(retry)
      })
    },

    /** The delete dialog's own button for the same: it steps aside for a sign-in sheet, and
     *  comes back once Cmdr can tell. */
    handleDeleteConnectDirectly(error: HiddenLinksDoubt) {
      const props = deleteDialogProps
      state.handleDeleteCancel()
      if (props) {
        connectAndAskAgain(error, () => {
          reopen({ kind: 'delete', props })
        })
      }
    },

    /** The error dialog's "Ask Finder to delete" after a cloud drive refused the trash: a new
     *  trash of exactly the items it kept, allowed to ask Finder (`ask-finder.ts`). */
    handleTransferErrorAskFinder() {
      const retry = transferErrorProps?.retry ?? null
      const error = transferErrorProps?.error
      const paths = error?.type === 'trash_refused' ? (error.finderMayTrash ?? []) : []
      startAgainFromErrorDialog(retry && askFinderPropsFrom(retry, paths), 'asked Finder')
    },

    handleNewFolderCreated(folderName: string) {
      const paneRef = newFolderDialogProps?.pane === 'right' ? deps.getRightPaneRef() : deps.getLeftPaneRef()
      const paneListingId = paneRef?.getListingId()
      const hasParent = paneRef?.hasParentEntry()

      showNewFolderDialog = false
      newFolderDialogProps = null
      deps.onRefocus()

      if (!paneListingId) return
      void moveCursorToNewFolder(
        paneListingId,
        folderName,
        paneRef,
        hasParent ?? false,
        deps.getShowHiddenFiles(),
        onDirectoryDiff,
        (args) => findFileIndex(args.listingId, args.filename, args.showHiddenFiles),
      )
    },

    handleNewFolderCancel() {
      showNewFolderDialog = false
      newFolderDialogProps = null
      deps.onRefocus()
    },

    handleNewFileCreated(fileName: string) {
      const paneRef = newFileDialogProps?.pane === 'right' ? deps.getRightPaneRef() : deps.getLeftPaneRef()
      const paneListingId = paneRef?.getListingId()
      const hasParent = paneRef?.hasParentEntry()
      const currentPath = newFileDialogProps?.currentPath ?? ''

      showNewFileDialog = false
      newFileDialogProps = null
      deps.onRefocus()

      if (paneListingId) {
        void moveCursorToNewFolder(
          paneListingId,
          fileName,
          paneRef,
          hasParent ?? false,
          deps.getShowHiddenFiles(),
          onDirectoryDiff,
          (args) => findFileIndex(args.listingId, args.filename, args.showHiddenFiles),
        )
      }

      // Open the newly created file in the default editor — but NOT for a file
      // created inside a zip: that's an async managed archive-edit, so the entry
      // doesn't exist yet when this runs (the create returns an op id, not a
      // landed path), and an archive-inner path isn't openable in an external
      // editor anyway. The cursor still lands on it after the edit's refresh.
      if (pathCrossesArchiveBoundary(currentPath)) return
      const fullPath = joinPath(currentPath, fileName)
      deps.onOpenInEditor(fullPath)
    },

    handleNewFileCancel() {
      showNewFileDialog = false
      newFileDialogProps = null
      deps.onRefocus()
    },

    handleAlertClose() {
      showAlertDialog = false
      alertDialogProps = null
      deps.onRefocus()
    },

    // --- Query methods ---

    /** Closes any confirmation dialog (new folder, new file, transfer, or delete) if open (for MCP). */
    closeConfirmationDialog() {
      if (showNewFolderDialog) {
        showNewFolderDialog = false
        newFolderDialogProps = null
        deps.onRefocus()
      }
      if (showNewFileDialog) {
        showNewFileDialog = false
        newFileDialogProps = null
        deps.onRefocus()
      }
      if (showTransferDialog) {
        showTransferDialog = false
        transferDialogProps = null
        deps.onRefocus()
      }
      if (showDeleteDialog) {
        showDeleteDialog = false
        deleteDialogProps = null
        deps.onRefocus()
      }
      if (attributesDialog.close()) deps.onRefocus()
      if (tagEditor.close()) deps.onRefocus()
      tagFilter.closeAndRefocus()
    },

    /**
     * Dismisses every dialog after one of them threw while rendering or tearing down.
     *
     * A dialog that throws mid-render leaves nothing on screen, but the `show*`
     * flag that opened it is already true, so `isConfirmationDialogOpen()` keeps
     * suppressing the pane's keyboard: the user is stuck with no dialog to
     * escape from. Clearing every flag (not only the confirmation ones
     * `closeConfirmationDialog` covers) and refocusing the pane is the one exit.
     * `DialogManager`'s `DialogBoundary` calls it as its `onClose`; the boundary
     * reports the throw and toasts.
     */
    dismissAllAfterDialogFailure() {
      showTransferDialog = false
      transferDialogProps = null
      showTransferProgressDialog = false
      transferProgressProps = null
      adopted.forget()
      showNewFolderDialog = false
      newFolderDialogProps = null
      showNewFileDialog = false
      newFileDialogProps = null
      showAlertDialog = false
      alertDialogProps = null
      showTransferErrorDialog = false
      transferErrorProps = null
      unlockFlow.forget()
      showDeleteDialog = false
      deleteDialogProps = null
      attributesDialog.close()
      tagEditor.close()
      tagFilter.close()
      deps.onRefocus()
    },

    isConfirmationDialogOpen(): boolean {
      return (
        showNewFolderDialog ||
        showNewFileDialog ||
        showTransferDialog ||
        showDeleteDialog ||
        attributesDialog.props !== null ||
        tagEditor.isOpen ||
        tagFilter.opening !== null
      )
    },

    /** Whether any transfer/delete-related dialog is open (used by canSwapPanes). */
    isAnyTransferDialogOpen(): boolean {
      return showTransferDialog || showTransferProgressDialog || showDeleteDialog
    },

    // The MCP `dialog_confirm` (`programmatic-confirm.ts`).
    ...programmaticConfirm,
  }
  return state
}
