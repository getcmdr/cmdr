// Unlock commands: hand a password to a locked container (an encrypted archive,
// a restic backup repo), cancel a check in flight, or forget the password.
//
// An archive only STORES the password (on the resolved `ArchiveVolume`,
// remember-for-this-archive, LRU-capped, forgotten on restart or eviction) and
// proves it on the retry. A repo CHECKS it before answering `unlocked` or
// `wrongPassword`, which takes a second or more, so the dialog names each check
// with an id it can cancel by.
//
// Backend: the container-neutral unlock seam,
// `apps/desktop/src-tauri/src/commands/file_system/unlock.rs`.

import { commands, type UnlockError, type UnlockOutcome } from '#lib/ipc/bindings.js'
import { TypedFailure } from '#lib/ipc/typed-failure.js'
import { forwardIpc, unwrapIpc, unwrapVoidIpc } from './ipc-types'

export type { ArchivePasswordPrompt, PasswordForgotten, UnlockError, UnlockOutcome } from '#lib/ipc/bindings.js'

/** An unlock or a forget that didn't reach a container, with the backend's typed reason. */
export class UnlockFailure extends TypedFailure<UnlockError> {
  constructor(failure: UnlockError) {
    super(failure, failure.type)
    this.name = 'UnlockFailure'
  }
}

function throwUnlockError(error: UnlockError): never {
  throw new UnlockFailure(error)
}

/**
 * Tries `password` on the container at `path` (the container itself or any
 * path inside it). Answers the container's typed outcome; throws an
 * {@link UnlockFailure} when it couldn't be asked (gone, timed out, cancelled
 * by {@link cancelContainerUnlock}). ❌ The password goes nowhere else.
 */
export async function unlockContainer(request: {
  parentVolumeId: string
  path: string
  password: string
  /** Save to the Keychain after a successful check. A container that keeps nothing (an archive) ignores it. */
  remember: boolean
  /** The caller's name for this check, for {@link cancelContainerUnlock}. */
  unlockId: string
}): Promise<UnlockOutcome> {
  const { parentVolumeId, path, password, remember, unlockId } = request
  const res = await commands.unlockContainer(parentVolumeId, path, password, remember, unlockId)
  if (res.status === 'error') throw new UnlockFailure(res.error)
  return res.data
}

export const cancelContainerUnlock = forwardIpc(() => commands.cancelContainerUnlock)

/**
 * Stores `password` for the archive at `archivePath` on `parentVolumeId`,
 * overwriting any previous one. `archivePath` may be the `.zip` itself or any inner path.
 */
export async function setArchivePassword(parentVolumeId: string, archivePath: string, password: string): Promise<void> {
  // An archive answers at once and keeps nothing outside this session, so
  // there's nothing to cancel and nothing to remember.
  await unlockContainer({
    parentVolumeId,
    path: archivePath,
    password,
    remember: false,
    unlockId: crypto.randomUUID(),
  })
}

export const forgetContainerPassword = unwrapVoidIpc(() => commands.forgetContainerPassword, throwUnlockError)

export const forgetSavedContainerPassword = unwrapIpc(() => commands.forgetSavedContainerPassword, throwUnlockError)

/** ❌ The password never rides this call: it carries the question, never the answer. */
export const notifyArchivePasswordPrompt = forwardIpc(() => commands.notifyArchivePasswordPrompt)

export const notifyArchivePasswordDismissed = forwardIpc(() => commands.notifyArchivePasswordDismissed)
