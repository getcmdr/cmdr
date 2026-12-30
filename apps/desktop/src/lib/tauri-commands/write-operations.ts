// Copy/move/delete operations + event handlers

import { type Event, listen, type UnlistenFn } from '@tauri-apps/api/event'
import {
  commands,
  events,
  type HomeFolderAction,
  type NameFilter,
  type OsJunkFiles,
  type ScanPreviewPurpose,
} from '#lib/ipc/bindings.js'
import { forwardIpc, listenEvent, listenVoidEvent, throwIpcError } from './ipc-types'
import type {
  ScanPreviewStartResult,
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
  WriteSourceItemsDoneEvent,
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
  WriteSourceItemsDoneEvent,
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
 * `osJunkFiles` and `onlyFiles` are what the transfer will leave out, so the totals match what it
 * writes; a delete passes neither, and only a plain copy has an `onlyFiles`. */
/** `previewId` is the caller's own (`crypto.randomUUID()`): it can free the preview by id before
 *  this answers, and a cancel that beats the start makes the backend walk nothing. */
export async function startScanPreview(
  previewId: string,
  sources: string[],
  purpose: ScanPreviewPurpose,
  progressIntervalMs?: number,
  sourceVolumeId?: string,
  osJunkFiles?: OsJunkFiles,
  onlyFiles?: NameFilter | null,
): Promise<ScanPreviewStart> {
  const res = await commands.startScanPreview(
    previewId,
    sources,
    sourceVolumeId ?? null,
    progressIntervalMs ?? null,
    purpose,
    osJunkFiles ?? null,
    onlyFiles ?? null,
  )
  return res.status === 'ok' ? res.data : { refusal: res.error }
}

/** A scan preview that started, or the backend's typed reason it wouldn't. */
export type ScanPreviewStart = ScanPreviewStartResult | { refusal: ScanPreviewRefusal }

export const cancelScanPreview = forwardIpc(() => commands.cancelScanPreview)

export const onScanPreviewProgress = listenEvent(() => events.scanPreviewProgress)

export const onScanPreviewComplete = listenEvent(() => events.scanPreviewComplete)

export const onScanPreviewError = listenEvent(() => events.scanPreviewError)

export const onScanPreviewCancelled = listenEvent(() => events.scanPreviewCancelled)

// ============================================================================
// Write operations (copy, move, delete)
// ============================================================================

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

/** The typed refusal a delete of `sources` would meet because folders on their network share may
 *  be links nobody can see, or `null` when it may go ahead. ❌ Never awaited before a dialog
 *  opens: it may connect to the share first, which takes as long as a sign-in. A call that throws
 *  answers `null`: the start itself refuses typed anyway. The rule is Rust's
 *  (`crates/cmdr-operations/src/share_links.rs`). */
export async function checkHiddenLinks(sources: string[], volumeId: string): Promise<WriteOperationError | null> {
  try {
    return await commands.checkHiddenLinks(sources, volumeId)
  } catch {
    return null
  }
}

/** Whether a move within the local disk renames in place: the folders holding the
 *  sources (`sourceFolders`, one per distinct parent, never every source) on the
 *  destination's filesystem. The Move dialog skips its scan preview on a yes, since the
 *  rename engine never reads one. A hint, not the engine's choice, and any doubt (a
 *  throw included) answers `false`, which keeps the scan. The rule is Rust's
 *  (`crates/cmdr-operations/src/rename_probe.rs`). */
export async function localMoveIsRename(sourceFolders: string[], destination: string): Promise<boolean> {
  try {
    return await commands.localMoveIsRename(sourceFolders, destination)
  } catch {
    return false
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

/** Compares a clash's two files again, after one of them couldn't be read. `true` when it started. */
export const retryConflictCompare = forwardIpc(() => commands.retryConflictCompare)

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

/**
 * Every item that has a name again since the last call, which a batch rename or its undo had left
 * hidden, oldest first. Draining, so each comes back once.
 */
export const takeRenamedItemsBack = forwardIpc(() => commands.takeRenamedItemsBack)

/**
 * Subscribe to `renamed-items-back-queued`, the nudge that the queue holds something new. It carries
 * nothing: call `takeRenamedItemsBack` to get it.
 *
 * ⚠️ It reaches EVERY window. Subscribe from the main window only.
 */
export const onRenamedItemsBackQueued = listenVoidEvent(() => events.renamedItemsBackQueued)

/**
 * The jobs a crash or a force quit cut off, newest first, for one message. Empty when there are none, and on every
 * call after the first.
 */
export const takeInterruptedJobs = forwardIpc(() => commands.takeInterruptedJobs)

/**
 * Subscribe to `interrupted-jobs-found`, the nudge that `takeInterruptedJobs` can answer now. It
 * carries nothing, and says nothing of whether there are any.
 *
 * ⚠️ It reaches EVERY window. Subscribe from the main window only.
 */
export const onInterruptedJobsFound = listenVoidEvent(() => events.interruptedJobsFound)

/**
 * Subscribe to `cut-rest-left`: a paste of cut files moved some and stopped, and the clipboard holds
 * the others now, still cut.
 *
 * ⚠️ It reaches EVERY window. Subscribe from the main window only.
 */
export const onCutRestLeft = listenEvent(() => events.cutRestLeft)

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

/** How far the engine's own comparison of a clash's two files has got. */
export const onWriteConflictCompareProgress = listenEvent(() => events.writeConflictCompareProgress)

/** Whether a clash's two files hold the same bytes. */
export const onWriteConflictCompared = listenEvent(() => events.writeConflictCompared)

/** Emitted as each top-level source item finishes, for gradual deselection. */
export const onWriteSourceItemsDone = listenEvent(() => events.writeSourceItemsDone)
