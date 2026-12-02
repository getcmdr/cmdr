// macOS custom-updater commands: check / download / install, preserving TCC /
// Full Disk Access by syncing files into the existing `.app` bundle (see
// `#lib/updates/updater.svelte.ts` for the full flow, including the non-macOS
// Tauri-plugin fallback). Plus the cross-platform background-check schedule.

import { commands } from '#lib/ipc/bindings.js'
import { throwServerRequestError } from '#lib/error-messages/server-request.js'
import { UpdateDownloadFailure } from '#lib/updates/update-download-failure.js'
import { UpdateInstallFailure } from '#lib/updates/update-install-failure.js'
import { forwardIpc, unwrapIpc, unwrapVoidIpc } from './ipc-types'

export type { BundleWriteBlocker, UpdateCheckOutcome, UpdateCheckTrigger } from '#lib/ipc/bindings.js'

export const updateWriteBlocker = unwrapIpc(() => commands.updateWriteBlocker)

export const updateBundlePath = forwardIpc(() => commands.updateBundlePath)

export const checkForUpdate = unwrapIpc(() => commands.checkForUpdate, throwServerRequestError)

export const downloadUpdate = unwrapVoidIpc(
  () => commands.downloadUpdate,
  (err) => {
    throw new UpdateDownloadFailure(err)
  },
)

export const installUpdate = unwrapIpc(
  () => commands.installUpdate,
  (err) => {
    throw new UpdateInstallFailure(err)
  },
)

/**
 * Milliseconds until the background update check is due for an interval of `intervalMs` (0 = now), or `null` when
 * the backend couldn't say. The backend remembers the last answered check across relaunches, so a relaunch within the
 * interval doesn't check again. Every platform, unlike the three commands above.
 */
export async function updateCheckDueIn(intervalMs: number): Promise<number | null> {
  try {
    return await commands.updateCheckDueIn(intervalMs)
  } catch {
    return null
  }
}

/**
 * Tells the backend a check finished: `answered` when the update server replied, whatever it said. Best-effort: a
 * failed record only means the next wake asks a stale schedule.
 */
export async function recordUpdateCheck(answered: boolean): Promise<void> {
  try {
    await commands.recordUpdateCheck(answered)
  } catch {
    // Nothing to do: the schedule is a courtesy to the network, never a gate on updating.
  }
}
