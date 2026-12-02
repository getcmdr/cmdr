// Operation-manager IPC: the queue window's view of every running/queued
// copy, move, delete, and trash operation, plus the pause/resume/cancel
// controls. The thin `operations-changed` event carries membership + lifecycle
// status; live per-row bars come from the separate `write-progress` stream
// (see `onWriteProgress` in `write-operations.ts`).

import type { UnlistenFn } from '@tauri-apps/api/event'
import { commands, events } from '#lib/ipc/bindings.js'
import { forwardIpc, listenEvent, listenVoidEvent, throwIpcError, unwrapIpc } from './ipc-types'
import type {
  LockedSourcesAnswer,
  LockedSourcesAnswerOutcome,
  OperationSnapshot,
  OperationsChanged,
  ProgressAxis,
  QueueMoveDirection,
  QueueMoveOutcome,
  QueueRowMenuAction,
  QueueRowMenuEntry,
  RetryOutcome,
  SourcesGoneAnswerOutcome,
  TransferTreeAncestor,
  TransferTreeRow,
  TransferTreeView,
  TransferTreeViewError,
  TransferTreeViewRequest,
  TreeRowKind,
  TreeRowState,
  TreeWindow,
  WriteLockedSourcesEvent,
  WriteSourcesGoneEvent,
} from '#lib/ipc/bindings.js'
import { popContextMenu } from './in-page-menus'

export type {
  LockedSourcesAnswer,
  LockedSourcesAnswerOutcome,
  OperationSnapshot,
  OperationsChanged,
  ProgressAxis,
  QueueMoveDirection,
  QueueMoveOutcome,
  QueueRowMenuAction,
  QueueRowMenuEntry,
  RetryOutcome,
  SourcesGoneAnswerOutcome,
  TransferTreeAncestor,
  TransferTreeRow,
  TransferTreeView,
  TransferTreeViewError,
  TransferTreeViewRequest,
  TreeRowKind,
  TreeRowState,
  TreeWindow,
  WriteLockedSourcesEvent,
  WriteSourcesGoneEvent,
}

export const listOperations = forwardIpc(() => commands.listOperations)

export const latestOperationProgress = forwardIpc(() => commands.latestOperationProgress)

/** A window of an operation's live transfer tree, or the backend's typed reason
 *  there's none. */
export type TransferTreeAnswer = TransferTreeView | { refusal: TransferTreeViewError }

/** One window of an operation's live transfer tree. A refusal (`unknown_operation`,
 *  `not_a_transfer`) is returned as a value, never thrown. */
export async function getTransferTreeView(
  operationId: string,
  request: TransferTreeViewRequest,
): Promise<TransferTreeAnswer> {
  const res = await commands.getTransferTreeView(operationId, request)
  return res.status === 'ok' ? res.data : { refusal: res.error }
}

export const releaseTransferTree = forwardIpc(() => commands.releaseTransferTree)

export const cancelOperation = forwardIpc(() => commands.cancelOperation)

export const onWriteSourcesGone = listenEvent(() => events.writeSourcesGone)

export const continueWithoutGoneSources = forwardIpc(() => commands.continueWithoutGoneSources)

export const onWriteLockedSources = listenEvent(() => events.writeLockedSources)

export const answerLockedSources = forwardIpc(() => commands.answerLockedSources)

export const cancelOperations = forwardIpc(() => commands.cancelOperations)

/** Pause one running operation in place (outcome dropped; surfaces read `operations-changed`). */
export async function pauseOperation(operationId: string): Promise<void> {
  await commands.pauseOperation(operationId)
}

/** Resume one paused operation (outcome dropped; surfaces read `operations-changed`). */
export async function resumeOperation(operationId: string): Promise<void> {
  await commands.resumeOperation(operationId)
}

/** Pause every running operation (counts dropped; surfaces read `operations-changed`). */
export async function pauseAll(): Promise<void> {
  await commands.pauseAll()
}

/** Resume every paused operation (counts dropped; surfaces read `operations-changed`). */
export async function resumeAll(): Promise<void> {
  await commands.resumeAll()
}

export const moveQueuedOperation = forwardIpc(() => commands.moveQueuedOperation)

export const placeQueuedOperation = forwardIpc(() => commands.placeQueuedOperation)

export const dismissFailedOperation = forwardIpc(() => commands.dismissFailedOperation)

export const retryFailedOperation = unwrapIpc(() => commands.retryFailedOperation)

export const onQueueSelectAll = listenVoidEvent(() => events.queueSelectAll)

/** Pops a queue row's right-click menu at the pointer, native or in-page (`popContextMenu`). */
export async function showQueueRowContextMenu(
  entries: QueueRowMenuEntry[],
  shortcuts: Record<string, string>,
): Promise<void> {
  await popContextMenu({ menu: 'queueRow', entries, shortcuts }, async () => {
    const res = await commands.showQueueRowContextMenu(entries, shortcuts)
    if (res.status === 'error') throwIpcError(res.error)
  })
}

/** An item picked from a queue row's right-click menu. Returns an `UnlistenFn`. */
export async function onQueueRowContextAction(callback: (action: QueueRowMenuAction) => void): Promise<UnlistenFn> {
  return events.queueRowContextAction.listen((event) => {
    callback(event.payload.action)
  })
}

export const dismissAllFailedOperations = forwardIpc(() => commands.dismissAllFailedOperations)

export const onOperationsChanged = listenEvent(() => events.operationsChanged)
