/**
 * Every dialog `DualPaneExplorer` can put on screen, and what each one does when
 * it settles.
 *
 * This module owns BIRTH CONTEXT: the operation this window started, the paths
 * it started with, and the pane work that follows from them. The pieces it
 * composes each own one thing it deliberately cannot:
 *
 * - `confirm-dialogs.svelte.ts`: the questions asked before a start (transfer
 *   and delete), and the birth context their answers start from.
 * - `transfer-error-dialog.svelte.ts`: the error dialog, and what each of its
 *   buttons starts.
 * - `completion-announcer.ts`: the toasts a finished operation leaves.
 * - `ask-finder-starts.ts`: the trash that toast's "Ask Finder to delete" starts.
 * - `new-item-dialogs.svelte.ts`: the New folder and New file dialogs.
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

import { getForegroundOperationId } from '#lib/file-operations/foreground-operation.svelte.js'
import { addToast } from '#lib/ui/toast/index.js'
import { startsInBackground } from '#lib/file-operations/background-by-default.js'
import { getSetting } from '#lib/settings/index.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { itemsDone } from '#lib/file-operations/transfer/transfer-complete-toast.js'
import type { HiddenLinksDoubt } from '#lib/file-operations/delete/delete-scan-state.svelte.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { transferOpLabel } from '../file-operations/transfer-op-label'
import { createTransferPaneEffects } from '../file-operations/transfer-pane-effects'
import { wasRefusedWhole } from '#lib/file-operations/transfer/transfer-error-so-far.js'
import { createAdoptedOperation } from '../file-operations/adopted-operation.svelte'
import { createUnlockFlow, containerName } from './unlock-flow.svelte'
import { createAttributesDialog } from './attributes-dialog.svelte'
import { createTagEditorSlots } from './tag-editor-slots.svelte'
import { createTagFilterSlot } from './tag-filter-slot.svelte'
import {
  createBackgroundOperations,
  type ArchiveNeedsPasswordError,
} from '../file-operations/background-operations.svelte'
import { createWhenDialogsClear } from './when-dialogs-clear.svelte'
import { createProgrammaticConfirm } from './programmatic-confirm'
import { getVolumes } from '#lib/stores/volume-store.svelte.js'
import { openRenameOnDuplicate } from '../file-operations/duplicate-rename'
import {
  KEPT_ORIGINALS_TOAST,
  keptOriginalsMessage,
  removeCompressedSources,
} from '../file-operations/compress-move-sources'
import { cloudOnlineOnlyRouting } from '../file-operations/cloud-trash-routing'
import { statPathsKinds } from '#lib/tauri-commands/index.js'
import type { TransferOperationType, WriteOperationError } from '../../types'
import type {
  AlertDialogPropsData,
  DialogStateDeps,
  OperationStartVerdict,
  TransferCompletePayload,
  CompletionView,
  TransferProgressPropsData,
  ConfirmedDialog,
} from './dialog-props'
import { connectDirectly } from '../../network/direct-connect'
import type { ProgressAtStop } from '#lib/tauri-commands/index.js'
import { isAnySoftDialogOpen } from '#lib/ui/open-dialogs.svelte.js'
import { announceOperationBlocked } from '../file-operations/operation-start-gate'
import { extractLandedNothing } from '../file-operations/extract-starts'
import type { SoftDialogId } from '#lib/ui/dialog-registry.js'
import { pluralize } from '#lib/utils/pluralize.js'
import { createCompletionAnnouncer } from './completion-announcer'
import { createConfirmDialogs } from './confirm-dialogs.svelte'
import { createNewItemDialogs } from './new-item-dialogs.svelte'
import { createTransferErrorDialog } from './transfer-error-dialog.svelte'
import { holdsCompressPassword, retryPropsFrom } from './restart-props'
import { createAskFinderStarts } from './ask-finder-starts'

const log = getAppLogger('fileExplorer')

export function createDialogState(deps: DialogStateDeps) {
  // Every `*Props` slot, here and in the modules below, is `$state.raw`: each is replaced
  // whole, never mutated, and a deep proxy over a 200,000-path `sourcePaths` (or
  // `sourceItems`) proxies every entry (the likely ~1.9 s before the transfer dialog
  // painted, #1948).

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

  // Alert dialog state
  let showAlertDialog = $state(false)
  let alertDialogProps = $state.raw<AlertDialogPropsData | null>(null)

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
      confirms.showTransferDialog ||
      showTransferProgressDialog ||
      newItems.showNewFolderDialog ||
      newItems.showNewFileDialog ||
      showAlertDialog ||
      errorDialog.showTransferErrorDialog ||
      unlockFlow.showDialog ||
      confirms.showDeleteDialog ||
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
        errorDialog.open(props.operationType, error, operationId, null)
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
        errorDialog.open(props.operationType, error, null, null, retryPropsFrom(props))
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
      // archive, or it's a zip now. An extract that landed nothing says that too, and so does a copy
      // that took only some files.
      const saysMore =
        props.operationType === 'trash'
          ? itemsDone(payload) > 0 || payload.appearedDuringMove !== null
          : payload.askedAboutArchive !== null || payload.leftOutByFilter > 0 || extractLandedNothing(props, payload)
      if (saysMore) announcer.announceCompletion(props, payload, operationId)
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
          confirms.showDeleteConfirmation(dialog)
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
      errorDialog.open(operationType, error, failedOperationId, progressAtStop)
    },
    askFinder: (paths) => {
      askFinder.askFinderWithoutBirth(paths)
    },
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

  /** Opens a confirmed dialog again, as it was: the person decides once more, over what Cmdr can
   *  tell now. Held while another dialog is up. ❗ Without the keys typed ahead of the first one
   *  (`pending-press-keys.ts`), or an old Enter would answer it for them. */
  function reopen(dialog: ConfirmedDialog): void {
    whenDialogsClear.run(() => {
      if (dialog.kind === 'delete') confirms.showDeleteConfirmation({ ...dialog.props, queuedKey: undefined })
      else confirms.showTransfer({ ...dialog.props, queuedKey: undefined, queuedOperations: undefined })
    })
  }

  /** Connects to the share directly, which turns its switch on: the press is the consent. The
   *  flow says itself why no connection came of it, and then nothing more happens. */
  function connectAndAskAgain(error: Pick<HiddenLinksDoubt, 'volumeId' | 'share'>, askAgain: () => void): void {
    void connectDirectly({ volumeId: error.volumeId, shareName: error.share, onConnected: askAgain })
  }

  const askFinder = createAskFinderStarts({
    getRightPaneRef: deps.getRightPaneRef,
    progressSlotTaken: () => progressSlotHolder() !== null,
    startBirthOperation,
    startInBackground: (props) => void background.start(props),
  })
  const announcer = createCompletionAnnouncer({
    getFocusedPaneRef: deps.getFocusedPaneRef,
    getExplorer: deps.getExplorer,
    askFinderAction: askFinder.askFinderAction,
  })
  const confirms = createConfirmDialogs({
    ...deps,
    startBirthOperation,
    startAllInBackground: (starts) => void background.startAll(starts),
  })
  const errorDialog = createTransferErrorDialog({
    startBirthOperation,
    startInBackground: (props) => void background.start(props),
    connectAndAskAgain,
    reopen,
    onRefocus: deps.onRefocus,
  })
  const newItems = createNewItemDialogs(deps)
  const attributesDialog = createAttributesDialog({ startBirthOperation, onRefocus: deps.onRefocus })
  const tagEditor = createTagEditorSlots({ startBirthOperation, onRefocus: deps.onRefocus })
  const tagFilter = createTagFilterSlot({ onRefocus: deps.onRefocus })

  const programmaticConfirm = createProgrammaticConfirm({
    isTransferDialogOpen: () => confirms.showTransferDialog && confirms.transferDialogProps !== null,
    isDeleteDialogOpen: () => confirms.showDeleteDialog && confirms.deleteDialogProps !== null,
    isNewFolderDialogOpen: () => newItems.showNewFolderDialog && newItems.newFolderDialogProps !== null,
    isNewFileDialogOpen: () => newItems.showNewFileDialog && newItems.newFileDialogProps !== null,
    isArchivePasswordOpen: () => unlockFlow.showDialog,
    supplyStoredPassword: () => {
      unlockFlow.supplyStoredPassword()
    },
  })

  return {
    // --- Reactive getters for template binding ---
    get showTransferDialog() {
      return confirms.showTransferDialog
    },
    get transferDialogProps() {
      return confirms.transferDialogProps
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
      return newItems.showNewFolderDialog
    },
    get newFolderDialogProps() {
      return newItems.newFolderDialogProps
    },
    get showNewFileDialog() {
      return newItems.showNewFileDialog
    },
    get newFileDialogProps() {
      return newItems.newFileDialogProps
    },
    get showAlertDialog() {
      return showAlertDialog
    },
    get alertDialogProps() {
      return alertDialogProps
    },
    get showTransferErrorDialog() {
      return errorDialog.showTransferErrorDialog
    },
    get transferErrorProps() {
      return errorDialog.transferErrorProps
    },
    get showUnlockDialog() {
      return unlockFlow.showDialog
    },
    get unlockProps() {
      return unlockFlow.props
    },
    get showDeleteDialog() {
      return confirms.showDeleteDialog
    },
    get deleteDialogProps() {
      return confirms.deleteDialogProps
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
      errorDialog.open(operationType, error, null, null)
    },

    mayCreateUnseen: confirms.mayCreateUnseen,
    showTransfer: confirms.showTransfer,
    showDeleteConfirmation: confirms.showDeleteConfirmation,
    showNewFolder: newItems.showNewFolder,
    showNewFile: newItems.showNewFile,

    /** Paste and Duplicate, which have no dialog. In the foreground, refuses (and says so) with the slot taken. */
    startTransferProgress(props: TransferProgressPropsData): OperationStartVerdict {
      if (!startsInBackground('main')) return startBirthOperation(props)
      void background.start({ ...props, startInBackground: true })
      deps.onRefocus()
      return 'started'
    },

    /** Shows a running operation (the queue row's Show button). Refuses an occupied slot: `adopted-operation.svelte.ts`. */
    foregroundOperation: adopted.foregroundOperation,

    /** The tag editor popover, and the rename dialog ⌘R puts in its place (`tag-editor-slots.svelte.ts`). */
    showTagEditor: tagEditor.showEditor,
    handleTagEditorClose: tagEditor.closeEditor,
    showTagRename: tagEditor.showRename,
    handleTagRenameConfirm: tagEditor.confirmRename,
    handleTagRenameCancel: tagEditor.cancelRename,

    /** Opens "Filter by tag…" (`tag-filter-slot.svelte.ts`). */
    showTagFilter: tagFilter.show,
    handleTagFilterClose: tagFilter.closeAndRefocus,

    /** Opens the Change attributes dialog (`attributes-dialog.svelte.ts`). */
    showChangeAttributes: attributesDialog.show,
    handleAttributesConfirm: attributesDialog.confirm,
    handleAttributesCancel: attributesDialog.cancel,

    /** Raises the browse-time password prompt (a listing of a header-encrypted
     *  archive or a locked repo). No transfer operation is involved. */
    showUnlockForBrowse: unlockFlow.promptForBrowse,

    // --- Handler functions (passed to DialogManager) ---

    handleTransferConfirm: confirms.handleTransferConfirm,
    handleTransferCancel: confirms.handleTransferCancel,
    handleDeleteConfirm: confirms.handleDeleteConfirm,
    handleTrashInBackground: confirms.handleTrashInBackground,
    handleDeleteCancel: confirms.handleDeleteCancel,

    /** The delete dialog's own "Connect directly": it steps aside for a sign-in sheet, and
     *  comes back once Cmdr can tell. */
    handleDeleteConnectDirectly(error: HiddenLinksDoubt) {
      const props = confirms.deleteDialogProps
      confirms.handleDeleteCancel()
      if (props) {
        connectAndAskAgain(error, () => {
          reopen({ kind: 'delete', props })
        })
      }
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

      announcer.announceCompletion(props, payload, settledOperationId, view)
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
    handleAdoptedComplete: adopted.handleComplete,
    handleAdoptedDoneClosed: adopted.handleDoneClosed,
    handleAdoptedCancelled: adopted.handleCancelled,
    handleAdoptedError: adopted.handleError,
    handleAdoptedQueue: adopted.handleQueue,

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

      const nothingWent = wasRefusedWhole(op, error, progressAtStop)
      paneEffects.refreshPanesAfterTransfer({ sourceUnchanged: nothingWent })
      if (nothingWent) paneEffects.leaveSourcePaneSelection()
      else paneEffects.clearSourcePaneAfterTransfer()

      const retry = transferProgressProps ? retryPropsFrom(transferProgressProps) : null
      showTransferProgressDialog = false
      transferProgressProps = null

      errorDialog.open(op, error, failedOperationId, progressAtStop, retry)
    },

    handleUnlockSubmit: unlockFlow.handleSubmit,
    handleUnlockCancel: unlockFlow.handleCancel,

    handleTransferErrorClose: errorDialog.handleTransferErrorClose,
    handleTransferErrorRetry: errorDialog.handleTransferErrorRetry,
    handleTransferErrorCopyAnyway: errorDialog.handleTransferErrorCopyAnyway,
    handleTransferErrorGoOnAnyway: errorDialog.handleTransferErrorGoOnAnyway,
    handleTransferErrorConnectDirectly: errorDialog.handleTransferErrorConnectDirectly,
    handleTransferErrorAskFinder: errorDialog.handleTransferErrorAskFinder,

    handleNewFolderCreated: newItems.handleNewFolderCreated,
    handleNewFolderCancel: newItems.handleNewFolderCancel,
    handleNewFileCreated: newItems.handleNewFileCreated,
    handleNewFileCancel: newItems.handleNewFileCancel,

    handleAlertClose() {
      showAlertDialog = false
      alertDialogProps = null
      deps.onRefocus()
    },

    // --- Query methods ---

    /** Closes any confirmation dialog (new folder, new file, transfer, or delete) if open (for MCP). */
    closeConfirmationDialog() {
      if (newItems.close()) deps.onRefocus()
      if (confirms.close()) deps.onRefocus()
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
      confirms.close()
      showTransferProgressDialog = false
      transferProgressProps = null
      adopted.forget()
      newItems.close()
      showAlertDialog = false
      alertDialogProps = null
      errorDialog.forget()
      unlockFlow.forget()
      attributesDialog.close()
      tagEditor.close()
      tagFilter.close()
      deps.onRefocus()
    },

    isConfirmationDialogOpen(): boolean {
      return (
        newItems.showNewFolderDialog ||
        newItems.showNewFileDialog ||
        confirms.showTransferDialog ||
        confirms.showDeleteDialog ||
        attributesDialog.props !== null ||
        tagEditor.isOpen ||
        tagFilter.opening !== null
      )
    },

    /** Whether any transfer/delete-related dialog is open (used by canSwapPanes). */
    isAnyTransferDialogOpen(): boolean {
      return confirms.showTransferDialog || showTransferProgressDialog || confirms.showDeleteDialog
    },

    // The MCP `dialog_confirm` (`programmatic-confirm.ts`).
    ...programmaticConfirm,
  }
}
