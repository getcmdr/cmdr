// Copy/move/delete operations + event handlers

import { type Event, listen, type UnlistenFn } from '@tauri-apps/api/event'
import {
  commands,
  events,
  type HomeFolderAction,
  type OsJunkFiles,
  type ScanPreviewPurpose,
} from '#lib/ipc/bindings.js'
import { forwardIpc, listenEvent, throwIpcError } from './ipc-types'
import type {
  ScanPreviewStartResult,
  ScanPreviewTotals,
  WriteOperationConfig,
  WriteOperationError,
  WriteOperationStartResult,
} from '../file-explorer/types'
// Event payload types now come from the generated typed-events bindings, so the
// Rust struct shapes (write-operations sink + scan-preview) drive the FE types.
import type {
  CompressedSizeEstimate,
  ConflictId,
  ConflictInfo,
  ConflictResolutionOutcome,
  DryRunResult,
  Initiator,
  ProgressAtStop,
  ScanPreviewCancelledEvent,
  ScanPreviewCompleteEvent,
  ScanPreviewErrorEvent,
  ScanPreviewProgressEvent,
  ScanPreviewRefusal,
  ScanProgressEvent,
  TransferActivity,
  TransferWaitReason,
  WriteCancelledEvent,
  WriteCompleteEvent,
  WriteConflictEvent,
  WriteConflictResolvedEvent,
  WriteErrorEvent,
  WriteProgressEvent,
  WriteSettledEvent,
  WriteSourceItemDoneEvent,
} from '#lib/ipc/bindings.js'

export type { Event, UnlistenFn }
export { listen }

// Re-export types for backward compatibility
export type {
  TransferActivity,
  TransferWaitReason,
  WriteCancelledEvent,
  WriteCompleteEvent,
  WriteConflictEvent,
  WriteConflictResolvedEvent,
  WriteErrorEvent,
  WriteOperationConfig,
  WriteOperationError,
  WriteOperationStartResult,
  WriteProgressEvent,
  WriteSettledEvent,
  WriteSourceItemDoneEvent,
  ConflictId,
  ConflictInfo,
  ConflictResolutionOutcome,
  DryRunResult,
  Initiator,
  ProgressAtStop,
  ScanProgressEvent,
  ScanPreviewStartResult,
  ScanPreviewRefusal,
  ScanPreviewProgressEvent,
  ScanPreviewCompleteEvent,
  ScanPreviewErrorEvent,
  ScanPreviewCancelledEvent,
  ScanPreviewTotals,
  CompressedSizeEstimate,
}

// ============================================================================
// Scan preview (for Copy dialog live stats)
// ============================================================================

/** Starts scanning source files immediately, emitting progress events for the Copy dialog.
 * When sourceVolumeId is provided and is not "root", the backend uses the Volume trait
 * (enabling MTP and other non-local volumes).
 * `purpose` names the dialog: a transfer's walk also builds the operation's live tree, and a
 * compress's local walk samples a compressed-size estimate.
 * A non-local id no volume answers for (an unplugged phone) comes back as a typed `refusal`
 * instead: nothing was walked and no preview exists.
 * `osJunkFiles` is what the transfer will leave out, so the totals match what it writes; a
 * delete passes nothing. */
export async function startScanPreview(
  sources: string[],
  purpose: ScanPreviewPurpose,
  progressIntervalMs?: number,
  sourceVolumeId?: string,
  osJunkFiles?: OsJunkFiles,
): Promise<ScanPreviewStart> {
  const res = await commands.startScanPreview(
    sources,
    sourceVolumeId ?? null,
    progressIntervalMs ?? null,
    purpose,
    osJunkFiles ?? null,
  )
  return res.status === 'ok' ? res.data : { refusal: res.error }
}

/** A scan preview that started, or the backend's typed reason it wouldn't. */
export type ScanPreviewStart = ScanPreviewStartResult | { refusal: ScanPreviewRefusal }

export const cancelScanPreview = forwardIpc(() => commands.cancelScanPreview)

/** Returns the cached scan-preview totals if the scan has completed; `null` otherwise.
 * Used to recover FE display state when scan events fire before listeners attach
 * (the watcher-backed oracle can finish in ~5 ms, beating the FE round-trip). */
export const checkScanPreviewStatus = forwardIpc(() => commands.checkScanPreviewStatus)

export const onScanPreviewProgress = listenEvent(() => events.scanPreviewProgress)

export const onScanPreviewComplete = listenEvent(() => events.scanPreviewComplete)

export const onScanPreviewError = listenEvent(() => events.scanPreviewError)

export const onScanPreviewCancelled = listenEvent(() => events.scanPreviewCancelled)

// ============================================================================
// Write operations (copy, move, delete)
// ============================================================================

/** Uses instant rename for same-filesystem, copy+delete for cross-filesystem. Same events as copyBetweenVolumes. */
export async function moveFiles(
  sources: string[],
  destination: string,
  config: WriteOperationConfig | undefined,
  initiator: Initiator,
): Promise<WriteOperationStartResult> {
  const res = await commands.moveFiles(sources, destination, config ?? null, initiator)
  if (res.status === 'error') throwIpcError(res.error)
  return res.data
}

/** Recursively deletes files and directories. Same events as copyBetweenVolumes. */
export async function deleteFiles(
  sources: string[],
  config: WriteOperationConfig | undefined,
  volumeId: string | undefined,
  initiator: Initiator,
): Promise<WriteOperationStartResult> {
  const res = await commands.deleteFiles(sources, volumeId ?? null, config ?? null, initiator)
  if (res.status === 'error') throwIpcError(res.error)
  return res.data
}

/** Moves files to macOS Trash. Same events as copyBetweenVolumes but with operationType: trash. */
export async function trashFiles(
  sources: string[],
  itemSizes: number[] | undefined,
  config: WriteOperationConfig | undefined,
  initiator: Initiator,
): Promise<WriteOperationStartResult> {
  const res = await commands.trashFiles(sources, itemSizes ?? null, config ?? null, initiator)
  if (res.status === 'error') throwIpcError(res.error)
  return res.data
}

/** What an F8 over these paths should actually run: the OS trash, or the permanent
 *  delete that online-only content in a cloud-storage folder forces. Also says
 *  whether a selected folder could still change that answer once its walk runs.
 *  The backend decides; see `crates/cmdr-operations/src/delete/cloud_trash.rs`. */
export const trashRoutingForPaths = forwardIpc(() => commands.trashRoutingForPaths)

/** The typed refusal a delete, move, or rename of `sources` would meet for the
 *  person's own home folder, or `null` when it may go ahead. Asked BEFORE a
 *  confirm dialog or the rename editor opens, so no confirm UI ever shows for a
 *  refused one. A call that throws answers `null`: the start itself refuses
 *  typed anyway. The rule is Rust's (`crates/cmdr-operations/src/home_folder.rs`). */
export async function checkHomeFolderGuard(
  sources: string[],
  volumeId: string,
  action: HomeFolderAction,
): Promise<WriteOperationError | null> {
  try {
    return await commands.checkHomeFolderGuard(sources, volumeId, action)
  } catch {
    return null
  }
}

export const cancelWriteOperation = forwardIpc(() => commands.cancelWriteOperation)

// ❌ There is deliberately NO wrapper for the cancel-every-operation command.
// Stopping the whole registry at once belongs to the quit gate
// (`src-tauri/src/quit/`), which calls it in Rust as the first step of its
// teardown. A frontend wrapper is how a window teardown once came to kill
// backgrounded transfers; pinned by `lib/quit/no-teardown-cancel.test.ts`,
// which is also why this note doesn't spell the name out.

/**
 * In Stop mode, the operation pauses on conflict and waits for this call to
 * proceed.
 *
 * `write-conflict` reaches every webview, so more than one surface can be
 * showing the same prompt. The returned outcome says whether THIS answer is the
 * one the operation acted on, so a surface that lost the race takes its own
 * prompt down instead of leaving the user looking at a question that's already
 * been answered.
 *
 * `conflictId` names the clash being answered; it arrives on the event. An
 * operation raises its clashes one at a time, so an answer sent for one that has
 * since been settled would otherwise decide the NEXT one, silently. Naming it
 * gets a `stale_answer` verdict instead.
 */
export const resolveWriteConflict = forwardIpc(() => commands.resolveWriteConflict)

/**
 * Starts comparing the two files of the clash `conflictId` names, while the
 * person decides (#778). Returns at once; the work reports through
 * `onWriteConflictCompareProgress` and exactly one `onWriteConflictCompared`.
 * A refusal is typed (`CompareRefusal`), never thrown.
 */
export const compareWriteConflict = forwardIpc(() => commands.compareWriteConflict)

/** Stops a running comparison. `true` when one was running; its verdict then says `cancelled`. */
export const cancelWriteConflictCompare = forwardIpc(() => commands.cancelWriteConflictCompare)

/** Where comparing the pending clash's files stands, for a surface that arrives after the events. */
export const pendingWriteConflictCompare = forwardIpc(() => commands.pendingWriteConflictCompare)

// ============================================================================
// Write operation event helpers
// ============================================================================

export const onWriteProgress = listenEvent(() => events.writeProgress)

export const onWriteComplete = listenEvent(() => events.writeComplete)

export const onWriteError = listenEvent(() => events.writeError)

export const onWriteCancelled = listenEvent(() => events.writeCancelled)

/** Emitted once per op after the spawned background task has fully torn
 *  down. See `WriteSettledEvent` for the ordering contract relative to the
 *  terminal outcome event. */
export const onWriteSettled = listenEvent(() => events.writeSettled)

/**
 * A drive or server came back carrying something an unfinished transfer left,
 * and Cmdr kept it: a move's staging folder, or a file that wasn't the size it
 * should be, under a ` (recovered)` name.
 *
 * Belongs to no operation: the transfer that left it ended in an earlier
 * session, or before the drive was unplugged. See `LeftoversKeptEvent`.
 */
export const onLeftoversKept = listenEvent(() => events.leftoversKept)

/** Only emitted in Stop conflict resolution mode. */
export const onWriteConflict = listenEvent(() => events.writeConflict)

/**
 * A Stop-mode clash is over: the operation took an answer for it and carried on.
 *
 * Every surface showing that clash drops it, including the ones that answered
 * nothing — another window won the race, or an agent answered over MCP. The
 * event NAMES the clash, because by the time it lands the operation may already
 * be parked on the next one.
 */
export const onWriteConflictResolved = listenEvent(() => events.writeConflictResolved)

/** Comparing a clash's files moved on. Throttled by the engine; names its clash. */
export const onWriteConflictCompareProgress = listenEvent(() => events.writeConflictCompareProgress)

/** Comparing a clash's files ended: exactly one per started comparison, naming its clash. */
export const onWriteConflictCompared = listenEvent(() => events.writeConflictCompared)

/** Emitted as each top-level source item finishes, for gradual deselection. */
export const onWriteSourceItemDone = listenEvent(() => events.writeSourceItemDone)
