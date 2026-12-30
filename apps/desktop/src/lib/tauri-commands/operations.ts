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
  StartNowOutcome,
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
  UndatedOriginalsAnswer,
  UndatedOriginalsOutcome,
  UnopenableArchiveAnswer,
  UnopenableArchiveAnswerOutcome,
  WriteSourcesGoneEvent,
  WriteUnopenableArchiveEvent,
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
  StartNowOutcome,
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
  UndatedOriginalsAnswer,
  UndatedOriginalsOutcome,
  UnopenableArchiveAnswer,
  UnopenableArchiveAnswerOutcome,
  WriteSourcesGoneEvent,
  WriteUnopenableArchiveEvent,
}

/** Snapshot of every operation the manager currently tracks (queued, running,
 *  paused, and recently-terminal until it's pruned). */
export const listOperations = forwardIpc(() => commands.listOperations)

/** The newest `write-progress` tick of every live operation that has emitted
 *  one. A paused operation emits nothing, so a window opening during the pause
 *  seeds its rows from this rather than waiting for the next Resume. */
export const latestOperationProgress = forwardIpc(() => commands.latestOperationProgress)

/** A window of an operation's live transfer tree, or the backend's typed reason
 *  there's none. */
export type TransferTreeAnswer = TransferTreeView | { refusal: TransferTreeViewError }

/** One window of an operation's live transfer tree: call it on mount and on each
 *  `write-progress` tick of the operation, with the view's own hand toggles and
 *  scroll position. `ready: false` while the operation scans. A refusal is an
 *  ordinary answer, never thrown: an operation that settled between two ticks
 *  answers `unknown_operation`, and a delete answers `not_a_transfer`. */
export async function getTransferTreeView(
  operationId: string,
  request: TransferTreeViewRequest,
): Promise<TransferTreeAnswer> {
  const res = await commands.getTransferTreeView(operationId, request)
  return res.status === 'ok' ? res.data : { refusal: res.error }
}

/** The dialog showing an operation's tree closed. A settled operation keeps its
 *  tree so that dialog can pull its final rows; this lets it go before the
 *  backend's safety TTL does. A no-op for a running operation. */
export const releaseTransferTree = forwardIpc(() => commands.releaseTransferTree)

/** Cancel one operation, keeping already-copied files (rollback = false). A
 *  queued op is dropped before it spawns; a running/paused op stops and keeps
 *  partials. */
export const cancelOperation = forwardIpc(() => commands.cancelOperation)

/** A queued operation found some of its sources gone when its turn came. With
 *  `next: 'awaiting_answer'` it waits for `continueWithoutGoneSources` or a
 *  cancel; with `'nothing_left'` it already completed and this only says why. */
export const onWriteSourcesGone = listenEvent(() => events.writeSourcesGone)

/** Carries a queued operation on with the sources that are still there. The
 *  outcome says whether this answer is the one that reached it. */
export const continueWithoutGoneSources = forwardIpc(() => commands.continueWithoutGoneSources)

/** A move found Locked items among what it moves and waits, before any byte
 *  moves, for `answerLockedSources` or a cancel. */
export const onWriteLockedSources = listenEvent(() => events.writeLockedSources)

/** Answers a move's Locked-items question: unlock them for the move, or skip
 *  them. The outcome says whether this answer is the one that reached it. */
export const answerLockedSources = forwardIpc(() => commands.answerLockedSources)

/** A person's compress would make an archive Cmdr couldn't open afterwards. It
 *  waits, before it packs anything, for `answerUnopenableArchive` or a cancel. */
export const onWriteUnopenableArchive = listenEvent(() => events.writeUnopenableArchive)

/** Answers that question: make the archive anyway, or a zip instead where the
 *  question offered one. The outcome says whether this answer is the one that
 *  reached it. */
export const answerUnopenableArchive = forwardIpc(() => commands.answerUnopenableArchive)

/** Answers what becomes of the originals a finished move left for want of a date
 *  (`AppearedDuringMove.undatedCount`). It takes the move's id alone: which files may
 *  go is the engine's record. */
export const answerUndatedOriginals = forwardIpc(() => commands.answerUndatedOriginals)

/** Cancel several operations at once (the "Cancel selected" action). Same
 *  keep-partials semantics as `cancelOperation`. */
export const cancelOperations = forwardIpc(() => commands.cancelOperations)

/** Pause one running operation in place. It keeps its lane slot and can be
 *  resumed; its snapshot status flips to `paused`.
 *
 *  The command answers with a `PauseOutcome`, dropped here on purpose: every
 *  frontend surface renders the live status from `operations-changed`, so none
 *  of them has to trust a return value. The MCP `queue` tool is the consumer
 *  that reads it, since an agent has nothing else to go on. */
export async function pauseOperation(operationId: string): Promise<void> {
  await commands.pauseOperation(operationId)
}

/** Resume one paused operation. Its `PauseOutcome` is dropped for the same
 *  reason as `pauseOperation`'s. */
export async function resumeOperation(operationId: string): Promise<void> {
  await commands.resumeOperation(operationId)
}

/** Pause every running operation. Its `PauseAllOutcome` counts are dropped for
 *  the same reason `pauseOperation`'s single outcome is: the queue window renders
 *  the live statuses. The MCP `queue` tool reads them. */
export async function pauseAll(): Promise<void> {
  await commands.pauseAll()
}

/** Resume every paused operation. Its counts are dropped like `pauseAll`'s. */
export async function resumeAll(): Promise<void> {
  await commands.resumeAll()
}

/** Move a waiting operation one place earlier or later in line (the queue
 *  window's ⌥↑ / ⌥↓). Running and paused operations keep their place. The
 *  outcome is the operation's place after the request, which the window
 *  announces: it's the one answer `operations-changed` can't give a screen
 *  reader, since the list re-renders silently. */
export const moveQueuedOperation = forwardIpc(() => commands.moveQueuedOperation)

/** Put a waiting operation at `position` in line (1-based, counting waiting
 *  operations only): the drop of a drag in the queue window. Answers like
 *  `moveQueuedOperation`, plus `unchanged` for a drop where it already was. */
export const placeQueuedOperation = forwardIpc(() => commands.placeQueuedOperation)

/** Start a waiting operation at once, beside whatever runs or is paused on its
 *  drives (the queue row's "Start now"). Unconfirmed, `shares_files` means it
 *  stayed put because its order may matter: ask, then send `confirmed`. */
export const startQueuedOperationNow = forwardIpc(() => commands.startQueuedOperationNow)

/** Drop one retained failure from the snapshot. Dismissal is always explicit —
 *  a failed row waits until someone reads it, however long that takes. */
export const dismissFailedOperation = forwardIpc(() => commands.dismissFailedOperation)

/** Start a retained failure again as a new operation (the queue row's Retry).
 *  The backend kept how it started (`routing/retry.rs`), so this works from any
 *  window. A started retry replaces the failed row; a refused one (the volume is
 *  gone) rejects with the typed `WriteOperationError` and leaves the row. */
export const retryFailedOperation = unwrapIpc(() => commands.retryFailedOperation)

/** One kept operation with everything it left behind, or `null` once it's dismissed. The rows in
 *  `operations-changed` say only how many files stayed, so whoever shows the list asks here. */
export const getKeptOperation = forwardIpc(() => commands.getKeptOperation)

/** Edit > Select all (⌘A) while the queue window is focused. The menu
 *  accelerator fires before the page's keydown sees ⌘A, so this is how the
 *  window learns of it (`menu_handlers.rs` routes it here instead of the native
 *  `selectAll:`). Returns an `UnlistenFn`. */
export const onQueueSelectAll = listenVoidEvent(() => events.queueSelectAll)

/** Pops a queue row's right-click menu at the pointer, native or in-page by the platform
 *  (`popContextMenu`). `entries` is the window's own list (`queue-row-menu.ts`); `shortcuts`
 *  labels each item with its key, from `boundShortcuts()`. The pick arrives through
 *  `onQueueRowContextAction`. */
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

/** Drop every retained failure (the queue toolbar's "Dismiss all"). */
export const dismissAllFailedOperations = forwardIpc(() => commands.dismissAllFailedOperations)

/** Subscribe to the thin registry snapshot (membership + lifecycle status). The
 *  queue window reduces this into its row set. Returns an `UnlistenFn`; call it
 *  on teardown or you leak the listener. */
export const onOperationsChanged = listenEvent(() => events.operationsChanged)
