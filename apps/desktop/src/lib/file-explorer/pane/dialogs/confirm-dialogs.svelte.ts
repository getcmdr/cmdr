/**
 * The two dialogs that ask before an operation starts, the copy/move/compress confirmation and the
 * delete/trash one: what each opened on, and the birth context the person's answer starts from.
 *
 * Built by `dialog-state.svelte.ts` with the birth start every operation takes, so a confirm can't
 * put a second operation in an occupied progress slot. Skipping the question ("Skip confirmation")
 * is decided here too, by answering it the way the dialog would have (`confirmation-skip.ts`).
 */

import { pressOfQueuedKey, startsInBackground } from '#lib/file-operations/background-by-default.js'
import { getSetting } from '#lib/settings/index.js'
import { getVolumes } from '#lib/stores/volume-store.svelte.js'
import { releasePromiseDrop, type Location } from '#lib/tauri-commands/index.js'
import { deleteItemCount } from '#lib/file-operations/delete/delete-dialog-utils.js'
import { startsFor } from '../file-operations/extract-starts'
import { renameInSourcePane } from '../file-operations/rename-in-place'
import { sourcePaneSideOf, type TransferDialogPropsData } from '../file-operations/transfer-operations'
import { isDestinationThere, skippedDeleteConfirmation, skippedTransferConfirmation } from './confirmation-skip'
import type {
  ConfirmOrigin,
  DeleteDialogPropsData,
  DialogStateDeps,
  OperationStartVerdict,
  TransferConfirmPayload,
  TransferProgressPropsData,
} from './dialog-props'
import { applyTrashPreference } from './trash-preference'

export interface ConfirmDialogsDeps extends DialogStateDeps {
  /** The birth start every operation takes (refuses an occupied progress slot, and says so). */
  startBirthOperation: (props: TransferProgressPropsData) => OperationStartVerdict
  /** Starts operations with no progress dialog. */
  startAllInBackground: (starts: TransferProgressPropsData[]) => void
}

/** "Only some files", for the one start that takes it: the backend refuses a filter on any other. */
function filterOfPlainCopy({
  operationType,
  extract,
  onlyFiles,
}: Pick<TransferConfirmPayload, 'operationType' | 'extract' | 'onlyFiles'>): Pick<
  TransferProgressPropsData,
  'onlyFiles'
> {
  return operationType === 'copy' && !extract && onlyFiles ? { onlyFiles } : {}
}

export function createConfirmDialogs(deps: ConfirmDialogsDeps) {
  // `$state.raw`, like every `*Props` slot: `dialog-state.svelte.ts` has the why (#1948).
  let showTransferDialog = $state(false)
  let transferDialogProps = $state.raw<TransferDialogPropsData | null>(null)

  let showDeleteDialog = $state(false)
  let deleteDialogProps = $state.raw<DeleteDialogPropsData | null>(null)

  /** Whether a drop's folder needs its dialog (`TransferDialogPropsData.confirmDestination`): probed
   *  only when confirmations are skipped, since the dialog tells otherwise. */
  async function mayCreateUnseen(destination: Location): Promise<boolean> {
    return deps.skipsConfirmations() && !(await isDestinationThere(destination, getVolumes()))
  }

  /** Opens the copy/move/compress confirmation, or, with confirmations skipped
   *  (`confirmation-skip.ts`), answers it the way the dialog would have. */
  function showTransfer(props: TransferDialogPropsData) {
    transferDialogProps = props
    const skipped = deps.skipsConfirmations() ? skippedTransferConfirmation(props, getVolumes()) : null
    if (skipped) handleTransferConfirm(skipped)
    else showTransferDialog = true
  }

  /** Opens the delete/trash confirmation, or, with confirmations skipped
   *  (`confirmation-skip.ts`), trashes right away. A permanent delete always asks,
   *  and with the trash turned off (`trash-preference.ts`) every delete is one. */
  function showDeleteConfirmation(requested: DeleteDialogPropsData) {
    const props = applyTrashPreference(requested, getSetting('fileOperations.useTrash'))
    deleteDialogProps = props
    const skipped = deps.skipsConfirmations() ? skippedDeleteConfirmation(props) : null
    // Skipping answers a trash only, so the start follows the key as in the dialog.
    if (skipped && startsInBackground(pressOfQueuedKey(props.queuedKey))) handleTrashInBackground(skipped.previewId)
    else if (skipped) handleDeleteConfirm(skipped.previewId, skipped.isPermanent)
    else showDeleteDialog = true
  }

  /** The birth context a confirmed delete or trash starts from, or `null` with
   *  no delete dialog up. An MCP `dialog_confirm`'s round-trip rides `origin`, so
   *  the start answers the agent that pressed. */
  function deleteBirthProps(
    previewId: string | null,
    operationType: 'delete' | 'trash',
    origin: ConfirmOrigin | undefined,
    onlyPaths?: string[],
  ): TransferProgressPropsData | null {
    if (!deleteDialogProps) return null
    const { items, itemSizes: sizes } = deleteDialogProps
    const sourcePaths = onlyPaths ?? deleteDialogProps.sourcePaths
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

  function handleTransferConfirm({
    destination,
    destinationName,
    volumeId,
    previewId,
    conflictResolution,
    operationType,
    preKnownConflicts,
    osJunkFiles,
    onlyFiles,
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
      sourcePaneSide: sourcePaneSideOf(transferDialogProps),
      destinationPath: destination,
      destinationName,
      direction: transferDialogProps.direction,
      previewId,
      sourceVolumeId: transferDialogProps.sourceVolumeId,
      destVolumeId: volumeId,
      conflictResolution,
      preKnownConflicts,
      osJunkFiles,
      ...filterOfPlainCopy({ operationType, extract, onlyFiles }),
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
      deps.startAllInBackground(starts)
      deps.onRefocus()
      return
    }
    // A refusal takes this dialog down too (above): the user answered it, and
    // leaving it stacked over the operation it can't join would say nothing.
    // The refusal itself does the talking.
    deps.startBirthOperation(starts[0])
  }

  function handleTransferCancel() {
    // A promised drop's files go with the dialog: no copy will read them.
    const promiseDropId = transferDialogProps?.promiseDropId
    if (promiseDropId) void releasePromiseDrop(promiseDropId)
    showTransferDialog = false
    transferDialogProps = null
    deps.onRefocus()
  }

  function handleDeleteConfirm(
    previewId: string | null,
    isPermanent: boolean,
    origin?: ConfirmOrigin,
    onlyPaths?: string[],
  ) {
    const props = deleteBirthProps(previewId, isPermanent ? 'delete' : 'trash', origin, onlyPaths)
    if (!props) return
    deps.startBirthOperation(props)
    showDeleteDialog = false
    deleteDialogProps = null
  }

  /** The delete dialog's F2 / Background button: a TRASH with no progress
   *  dialog. It takes no mode on purpose, so a permanent delete can't be
   *  started out of sight from here, whatever the dialog sends. */
  function handleTrashInBackground(previewId: string | null, origin?: ConfirmOrigin) {
    const props = deleteBirthProps(previewId, 'trash', origin)
    if (!props) return
    showDeleteDialog = false
    deleteDialogProps = null
    deps.startAllInBackground([{ ...props, startInBackground: true }])
    deps.onRefocus()
  }

  function handleDeleteCancel() {
    showDeleteDialog = false
    deleteDialogProps = null
    deps.onRefocus()
  }

  /** Takes down whichever is up, without a refocus. Whether one was. */
  function close(): boolean {
    const wasOpen = showTransferDialog || showDeleteDialog
    showTransferDialog = false
    transferDialogProps = null
    showDeleteDialog = false
    deleteDialogProps = null
    return wasOpen
  }

  return {
    get showTransferDialog() {
      return showTransferDialog
    },
    get transferDialogProps() {
      return transferDialogProps
    },
    get showDeleteDialog() {
      return showDeleteDialog
    },
    get deleteDialogProps() {
      return deleteDialogProps
    },
    mayCreateUnseen,
    showTransfer,
    showDeleteConfirmation,
    handleTransferConfirm,
    handleTransferCancel,
    handleDeleteConfirm,
    handleTrashInBackground,
    handleDeleteCancel,
    close,
  }
}
