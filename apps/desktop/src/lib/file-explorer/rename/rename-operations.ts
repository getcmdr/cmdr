/**
 * Rename save flow: trim -> validate -> extension check -> conflict check -> backend rename.
 * Pure logic module. Returns instructions instead of calling Tauri directly,
 * except for the actual backend calls which are awaited.
 */

import { extensionChangeNeedsConfirmation, validationMessage } from '#lib/utils/filename-validation.js'
import { fileExtension, kindOfRenamedName } from '#lib/utils/file-extension.js'
import { tString } from '#lib/intl/messages.svelte.js'

export interface ConflictFileInfo {
  name: string
  size: number
  /** Unix timestamp in seconds, or null/undefined if unavailable. Group A wire-format: IPC sends `null`. */
  modifiedAt: number | null | undefined
  /** A folder: replacing it would take everything inside, so the dialog asks differently. */
  isDirectory: boolean
}

export type RenameConflictResolution = 'overwrite-trash' | 'overwrite-delete' | 'cancel' | 'continue'
import {
  checkRenamePermission,
  checkRenameValidity,
  renameFile,
  type RenameValidityResult,
} from '#lib/tauri-commands/index.js'
import { asMutationError } from '#lib/file-operations/mutation-error.js'
import { mutationErrorNamesNextStep, renderMutationError } from '#lib/file-operations/mutation-error-messages.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { shownOriginalName, type RenameTarget } from './rename-state.svelte'
import type { ExtensionChangePolicy } from '#lib/settings/index.js'

const log = getAppLogger('rename')

/** Why a rename didn't happen: the sentence, and whether it tells the person what to do. */
export interface RenameRefusal {
  message: string
  namesNextStep?: boolean
}

/** How a rename that outlived the backend's reply deadline ended. */
export type RenameSettled = { type: 'success'; newName: string } | ({ type: 'error' } & RenameRefusal)

export type RenameResult =
  | { type: 'noop' }
  | ({ type: 'error' } & RenameRefusal)
  /** The volume is slow and the rename is still running: it may well land. `settled` says how it ended. */
  | { type: 'still-renaming'; settled: Promise<RenameSettled> }
  | { type: 'extension-ask'; oldExtension: string; newExtension: string }
  | { type: 'conflict'; validity: RenameValidityResult }
  | { type: 'success'; newName: string }
  /** The rename copies too much to start unasked (a big S3 folder): the caller
   *  opens the Move dialog prefilled with `newName`, and nothing renamed yet. */
  | { type: 'confirm-move'; newName: string }

/**
 * Runs the full rename save flow.
 * Stops at the first point requiring user interaction (extension dialog or conflict dialog).
 */
export async function executeRenameSave(
  target: RenameTarget,
  trimmedName: string,
  extensionPolicy: ExtensionChangePolicy,
  skipExtensionCheck?: boolean,
  volumeId?: string,
): Promise<RenameResult> {
  // No-op if name unchanged, as the person saw it: the editor's prefill is the SHOWN name.
  if (trimmedName === shownOriginalName(target)) {
    return { type: 'noop' }
  }

  // Check extension change (case-only, known-equivalent, and non-package folder changes are silently allowed)
  if (
    !skipExtensionCheck &&
    extensionPolicy === 'ask' &&
    extensionChangeNeedsConfirmation(target.originalName, trimmedName, target.nameKind)
  ) {
    return {
      type: 'extension-ask',
      oldExtension: fileExtension(target.originalName, target.nameKind),
      newExtension: fileExtension(trimmedName, kindOfRenamedName(target.nameKind, trimmedName)),
    }
  }

  // Backend validity check (authoritative, checks conflicts via inode comparison on local FS,
  // or Volume trait's get_metadata on MTP and other non-local volumes)
  let validity: RenameValidityResult
  try {
    validity = await checkRenameValidity(target.parentPath, target.originalName, trimmedName, volumeId)
  } catch (e) {
    // Same typed vocabulary as the rename itself, so a validity check that can't
    // run reads in the user's own language rather than in `diskutil` English.
    return { type: 'error', ...renameRefusal(e, target.isDirectory, trimmedName) }
  }

  if (!validity.valid) {
    return {
      type: 'error',
      message: validity.error
        ? validationMessage(validity.error, target.isDirectory)
        : tString('fileOperations.validation.nameNotUsable', { kind: target.isDirectory ? 'folder' : 'file' }),
    }
  }

  // Conflict detected (and not a case-only rename of the same file)
  if (validity.hasConflict && !validity.isCaseOnlyRename) {
    return { type: 'conflict', validity }
  }

  // A rename that copies past the small-rename count waits for the Move dialog.
  // A small one (`confirmFirst` false) goes through `renameFile`, which starts
  // it as a background move by itself.
  if (validity.byMove?.confirmFirst) {
    return { type: 'confirm-move', newName: trimmedName }
  }

  // Perform the rename
  return performRename(target, trimmedName, false, volumeId)
}

/**
 * Performs the actual rename call.
 * @param force - If true, overwrites the destination (used after conflict resolution).
 */
export async function performRename(
  target: RenameTarget,
  newName: string,
  force: boolean,
  volumeId?: string,
): Promise<RenameResult> {
  // The edited text goes as is: the backend reads it over the name's own spelling
  // (`RenameTarget::edited`), so an untouched escape keeps its byte.

  // Whichever comes first: the rename's end, or the backend saying it's still
  // running. The second hands the caller `settled` so the editor needn't wait.
  let reportStillRunning!: () => void
  const stillRunning = new Promise<'still-running'>((resolve) => {
    reportStillRunning = () => {
      resolve('still-running')
    }
  })
  const settled = renameFile(target.path, newName, force, volumeId, target.initiator, {
    onStillRunning: reportStillRunning,
  }).then(
    (): RenameSettled => ({ type: 'success', newName }),
    (e: unknown): RenameSettled => ({ type: 'error', ...renameRefusal(e, target.isDirectory, newName) }),
  )
  const first = await Promise.race([settled, stillRunning])
  return first === 'still-running' ? { type: 'still-renaming', settled } : first
}

/**
 * The one sentence a rename refusal says.
 *
 * The backend's answer is typed, so the words come from the catalog in the
 * user's own language. A value that never reached the typed path at all (a
 * thrown `Error` from the IPC layer itself) reads as the same honest fallback
 * the backend would have sent, with the raw value logged instead of shown.
 */
function renameRefusal(e: unknown, isDirectory: boolean, newName?: string): RenameRefusal {
  const failure = asMutationError(e)
  if (failure) {
    return {
      message: renderMutationError(failure, isDirectory ? 'folder' : 'file', newName),
      ...(mutationErrorNamesNextStep(failure) ? { namesNextStep: true } : {}),
    }
  }
  log.warn('A rename call threw an untyped value: {error}', { error: e })
  return { message: renderMutationError({ type: 'unexpected', detail: '' }, isDirectory ? 'folder' : 'file') }
}

/**
 * Checks rename permission and returns the refusal to show, or null if permitted.
 *
 * `volumeId` rides along because the check is a LOCAL one: the backend answers
 * `Ok` untouched for a volume that serves its own I/O, whose paths no `lstat`
 * can open.
 */
export async function checkPermission(
  path: string,
  isDirectory = false,
  volumeId?: string,
): Promise<RenameRefusal | null> {
  try {
    await checkRenamePermission(path, volumeId)
    return null
  } catch (e) {
    return renameRefusal(e, isDirectory)
  }
}
