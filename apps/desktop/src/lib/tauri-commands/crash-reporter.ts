// Crash reporter commands

import { commands } from '#lib/ipc/bindings.js'
import type { CrashReport, CrashSendOutcome } from '#lib/ipc/bindings.js'
import { throwServerRequestError } from '#lib/error-messages/server-request.js'
import { forwardIpc } from './ipc-types'

export type { CrashReport, CrashSendOutcome }

/** Checks for a pending crash report from a previous session. */
export const checkPendingCrashReport = forwardIpc(() => commands.checkPendingCrashReport)

/** Deletes the crash report without sending. */
export const dismissCrashReport = forwardIpc(() => commands.dismissCrashReport)

/**
 * Sends the backend-owned pending report with this id, then deletes that same local file. A send
 * that doesn't land throws a `ServerRequestFailure` and keeps the file for the next launch. A build
 * that doesn't send answers `keptUnsent` and keeps the file aside: ❌ never word that as sent.
 */
export async function sendCrashReport(reportId: string, email?: string): Promise<CrashSendOutcome> {
  const result = await commands.sendCrashReport(reportId, email ?? null)
  if (result.status === 'error') throwServerRequestError(result.error)
  return result.data
}
