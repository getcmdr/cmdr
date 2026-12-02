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

export const resolveWriteConflict = forwardIpc(() => commands.resolveWriteConflict)

// ============================================================================
// Write operation event helpers
// ============================================================================

export const onWriteProgress = listenEvent(() => events.writeProgress)

export const onWriteComplete = listenEvent(() => events.writeComplete)

export const onWriteError = listenEvent(() => events.writeError)

export const onWriteCancelled = listenEvent(() => events.writeCancelled)

export const onWriteSettled = listenEvent(() => events.writeSettled)

export const onLeftoversKept = listenEvent(() => events.leftoversKept)

/** Only emitted in Stop conflict resolution mode. */
export const onWriteConflict = listenEvent(() => events.writeConflict)

export const onWriteConflictResolved = listenEvent(() => events.writeConflictResolved)

export const onWriteSourceItemDone = listenEvent(() => events.writeSourceItemDone)
