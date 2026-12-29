/**
 * The "Skip confirmation" setting (`fileOperations.skipConfirmation`): which
 * copy, move, and trash confirmations it may leave out, and the answer a skipped
 * one gives in the dialog's place.
 *
 * Every entry point (F5/F6/F8, the F-key bar, the palette, the menus, drag and
 * drop) opens its confirmation through `dialog-state.svelte.ts`'s `showTransfer`
 * / `showDeleteConfirmation`, and those two are the only callers here. So the
 * skip is decided once, after each entry point's own guards have already run
 * (read-only destination, search results, operation gate).
 *
 * A skipped dialog answers with exactly what it would have preselected: the
 * destination it prefills (the other pane, volume-relative like its path box),
 * the volume it opened on, "Ask for each" on conflicts (the progress dialog asks),
 * and no scan preview (the backend walks the sources itself, as it does for
 * paste and Duplicate). It starts as the dialog's Enter would, or as its F2 when that
 * was typed while the press waited (`queuedKey`, `background-by-default.ts`). Nobody
 * saw the dialog's line about what a move loses at the destination either, so the
 * backend keeps those originals (`warnedOfLostStreams`).
 *
 * The dialog still shows whenever it carries something the user has to see or
 * decide, which is what every `null` below means:
 *
 * - A permanent delete, ever. That covers Shift+F8, a volume with no trash, an
 *   archive entry, and online-only cloud content (all arrive as `isPermanent` or
 *   `!supportsTrash`), plus a cloud FOLDER whose scan may turn the trash into a
 *   delete mid-walk.
 * - Compress (it names the new archive) and rename mode (the S3 rename that
 *   copies; a billed operation the user opted into via F2).
 * - A destination the dialog would refuse with a red path error: inside a
 *   source, or a move into the folder the items already sit in. Skipping would
 *   either fail later or do nothing, silently.
 * - S3 on either side: the dialog's cost line is the only place the price
 *   shows.
 * - A change to a signed app or code package (`.jar`, `.apk`, …): a copy or
 *   move into one, or a move out of one. The dialog says it leaves the package
 *   unsigned.
 * - A move of files this run didn't put on the clipboard itself (`alwaysAsk`): nothing vouches for
 *   what the clipboard names.
 * - A drop into a folder nobody can vouch for (`confirmDestination`). One that's gone, or that
 *   couldn't be checked: the transfer would create it, which only the dialog says, and a tab nobody
 *   is looking at has no watcher, so it can name a folder that was renamed or trashed long ago. Or
 *   one the drag's label didn't name: only the dialog says where the files go then.
 * - Anything a person didn't start: only a `user` initiator skips, so a new
 *   initiator, or a payload that names none, gets the dialog.
 */

import { pressOfQueuedKey, startsInBackground } from '#lib/file-operations/background-by-default.js'
import { getPathValidationError } from '#lib/file-operations/transfer/transfer-dialog-logic.js'
import { toVolumeRelativePath } from '#lib/file-operations/transfer/transfer-dialog-utils.js'
import { validateDirectoryPath } from '#lib/utils/filename-validation.js'
import { capabilitiesFor, capabilitiesForInfo } from '../volume/volume-capabilities'
import { isInsideSignedPackage } from '../volume/archive-paths'
import { destinationExists, type Initiator, type Location } from '#lib/tauri-commands/index.js'
import type { DeleteDialogPropsData, TransferConfirmPayload } from './dialog-props'
import type { TransferDialogPropsData } from '../file-operations/transfer-operations'
import type { VolumeInfo } from '../../types'

/** What a skipped delete confirmation answers: `handleDeleteConfirm`'s arguments. */
export interface DeleteConfirmAnswer {
  previewId: null
  isPermanent: false
}

function isFromAgent(props: { initiator: Initiator }): boolean {
  return props.initiator !== 'user'
}

function isS3(volumeId: string, volumes: readonly VolumeInfo[]): boolean {
  const info = volumes.find((v) => v.id === volumeId)
  return (info ? capabilitiesForInfo(info) : capabilitiesFor(volumeId)).kind === 's3'
}

/**
 * Whether the transfer changes a signed package (a copy or move into one, or a move out of one):
 * the dialog says that leaves it unsigned, which a skipped dialog can't.
 */
function changesSignedPackage(props: TransferDialogPropsData): boolean {
  if (isInsideSignedPackage(props.destinationPath)) return true
  return props.operationType === 'move' && isInsideSignedPackage(props.sourceFolderPath)
}

/** Whether what it carries, or who started it, calls for the dialog wherever the files go. */
function asksWhateverTheSetting(props: TransferDialogPropsData): boolean {
  return props.newName !== undefined || props.alwaysAsk === true || isFromAgent(props)
}

/** Whether the dialog would say something nobody hears otherwise: a folder to look at, a signature it breaks. */
function warnsInDialog(props: TransferDialogPropsData): boolean {
  return props.confirmDestination === true || changesSignedPackage(props)
}

/**
 * Whether the folder a drop aims at is known to exist, for `confirmDestination`. Asked while the
 * drop still waits, ❌ not in `showTransfer`: that one is synchronous, and a key pressed during a
 * probe there would reach the pane. "Couldn't tell" (a timeout, a lost connection) is `false`, so
 * the dialog shows: a move into a folder that may be gone would create it unseen.
 */
export async function isDestinationThere(destination: Location, volumes: readonly VolumeInfo[]): Promise<boolean> {
  const { volumeId, path } = destination
  // The spelling the skipped dialog would have probed and answered with.
  const relative = toVolumeRelativePath(path, volumes.find((v) => v.id === volumeId)?.path ?? '/')
  if (validateDirectoryPath(relative).severity === 'error') return false
  try {
    const found = await destinationExists(relative, volumeId)
    return !found.timedOut && found.data
  } catch {
    return false
  }
}

/** The confirm a skipped transfer dialog gives, or `null` when the dialog must show. */
export function skippedTransferConfirmation(
  props: TransferDialogPropsData,
  volumes: readonly VolumeInfo[],
): TransferConfirmPayload | null {
  const { operationType, sourcePaths } = props
  if (operationType !== 'copy' && operationType !== 'move') return null
  if (asksWhateverTheSetting(props)) return null
  if (isS3(props.sourceVolumeId, volumes) || isS3(props.currentVolumeId, volumes)) return null

  const volumePath = volumes.find((v) => v.id === props.currentVolumeId)?.path ?? '/'
  // The folder, never the dialog's single-item `folder/name` prefill: a skipped
  // dialog names nothing, so every item keeps its name (no `destinationName`).
  const destination = toVolumeRelativePath(props.destinationPath, volumePath)
  if (validateDirectoryPath(destination).severity === 'error') return null
  const roots = {
    sourceVolumePath: volumes.find((v) => v.id === props.sourceVolumeId)?.path ?? '/',
    destinationVolumePath: volumePath,
  }
  if (getPathValidationError(sourcePaths, destination, operationType, roots) !== null) return null
  if (warnsInDialog(props)) return null

  return {
    destination,
    volumeId: props.currentVolumeId,
    previewId: null,
    conflictResolution: 'stop',
    operationType,
    preKnownConflicts: [],
    ...(startsInBackground(pressOfQueuedKey(props.queuedKey)) ? { startInBackground: true } : {}),
  }
}

/** The confirm a skipped delete dialog gives (always a trash), or `null` when it must show. */
export function skippedDeleteConfirmation(props: DeleteDialogPropsData): DeleteConfirmAnswer | null {
  if (props.isPermanent || !props.supportsTrash || props.isArchive === true) return null
  if (props.cloudOnlineOnly != null || props.cloudFolderMayHoldOnlineOnly === true) return null
  if (isFromAgent(props)) return null
  return { previewId: null, isPermanent: false }
}
