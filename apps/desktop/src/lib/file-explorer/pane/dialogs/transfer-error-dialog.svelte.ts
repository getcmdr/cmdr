/**
 * The error dialog's slot: the failure it shows, and what each of its buttons starts. Built by
 * `dialog-state.svelte.ts`, which owns birth context: every start here goes through the same birth
 * start (or background start) a new operation takes, with the failed one's props
 * (`restart-props.ts`).
 */

import { dismissFailedOperation, type ProgressAtStop } from '#lib/tauri-commands/index.js'
import { getForegroundFailureId, setForegroundFailureId } from '#lib/file-operations/foreground-operation.svelte.js'
import type { HiddenLinksDoubt } from '#lib/file-operations/delete/delete-scan-state.svelte.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { transferOpLabel } from '../file-operations/transfer-op-label'
import type { TransferOperationType, WriteOperationError } from '../../types'
import type {
  ConfirmedDialog,
  OperationStartVerdict,
  TransferErrorPropsData,
  TransferProgressPropsData,
} from './dialog-props'
import { stoppedOperation } from '#lib/file-operations/partly-done/stopped-operation.js'
import { askFinderPropsFrom } from './restart-props'

const log = getAppLogger('fileExplorer')

export interface TransferErrorDialogDeps {
  /** The birth start every operation takes (refuses an occupied progress slot, and says so). */
  startBirthOperation: (props: TransferProgressPropsData) => OperationStartVerdict
  /** Starts an operation with no progress dialog. */
  startInBackground: (props: TransferProgressPropsData) => void
  /** Connects to a share directly, then calls `askAgain`. */
  connectAndAskAgain: (error: Pick<HiddenLinksDoubt, 'volumeId' | 'share'>, askAgain: () => void) => void
  /** Opens a dialog the person had confirmed again, as it was. */
  reopen: (dialog: ConfirmedDialog) => void
  onRefocus: () => void
}

export function createTransferErrorDialog(deps: TransferErrorDialogDeps) {
  let showTransferErrorDialog = $state(false)
  let transferErrorProps = $state.raw<TransferErrorPropsData | null>(null)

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
    const stopped = stoppedOperation(failedOperationId, retry)
    transferErrorProps = { operationType, error, progressAtStop, retry, stopped }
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
      deps.startInBackground(retry)
      deps.onRefocus()
    } else if (deps.startBirthOperation(retry) === 'started') {
      log.info('{op} {how} from the error dialog', { op: transferOpLabel(op), how })
    } else {
      deps.onRefocus()
    }
  }

  function handleTransferErrorClose() {
    // The user has read this one, so the copy in the operation queue has done
    // its job: drop it.
    settleTransferError()
    deps.onRefocus()
  }

  /** The error dialog's Retry: the same operation again, through the same start
   *  every new operation takes. A new operation, so the failed one is settled
   *  like a close. */
  function handleTransferErrorRetry() {
    startAgainFromErrorDialog(transferErrorProps?.retry ?? null, 'retried')
  }

  /** The error dialog's "Copy anyway" after a space shortfall: the same copy
   *  again, told to skip the free-space check. The shortfall figure is an upper
   *  bound (files already there can make the copy need less), so it's the
   *  person's call; a destination that really fills up still stops the copy. */
  function handleTransferErrorCopyAnyway() {
    const retry = transferErrorProps?.retry ?? null
    startAgainFromErrorDialog(retry && { ...retry, spaceShortfall: 'proceed' }, 'started anyway')
  }

  /** The error dialog's "Go on anyway", where nobody can tell a share's links from its
   *  folders: the same operation again, which the person now knows may follow one. */
  function handleTransferErrorGoOnAnyway() {
    const retry = transferErrorProps?.retry ?? null
    startAgainFromErrorDialog(retry && { ...retry, acceptHiddenLinks: true }, 'went on despite hidden links')
  }

  /** The error dialog's "Turn on direct connection" / "Connect directly": connects, then asks
   *  the question the person had confirmed again (`connectAndAskAgain`). */
  function handleTransferErrorConnectDirectly() {
    const error = transferErrorProps?.error
    const retry = transferErrorProps?.retry ?? null
    if (error?.type !== 'folders_may_be_links' && error?.type !== 'link_on_mount') return
    settleTransferError()
    deps.onRefocus()
    deps.connectAndAskAgain(error, () => {
      if (retry?.askedIn) deps.reopen(retry.askedIn)
      // Nothing asked before this one started (a paste), so what the person pressed for is the start,
      // out of sight again if it was.
      else if (retry?.startInBackground) deps.startInBackground(retry)
      else if (retry) deps.startBirthOperation(retry)
    })
  }

  /** The error dialog's "Ask Finder to delete" after a cloud drive refused the trash: a new
   *  trash of exactly the items it kept, allowed to ask Finder (`ask-finder.ts`). */
  function handleTransferErrorAskFinder() {
    const retry = transferErrorProps?.retry ?? null
    const error = transferErrorProps?.error
    const paths = error?.type === 'trash_refused' ? (error.finderMayTrash ?? []) : []
    startAgainFromErrorDialog(retry && askFinderPropsFrom(retry, paths), 'asked Finder')
  }

  return {
    get showTransferErrorDialog() {
      return showTransferErrorDialog
    },
    get transferErrorProps() {
      return transferErrorProps
    },
    open: openTransferError,
    handleTransferErrorClose,
    handleTransferErrorRetry,
    handleTransferErrorCopyAnyway,
    handleTransferErrorGoOnAnyway,
    handleTransferErrorConnectDirectly,
    handleTransferErrorAskFinder,
    /** Takes the dialog down with nothing settled (dismiss-all): the failure stays in the queue. */
    forget() {
      showTransferErrorDialog = false
      transferErrorProps = null
    },
  }
}
