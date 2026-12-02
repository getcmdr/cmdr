// Crash reporter commands

import { commands } from '#lib/ipc/bindings.js'
import type { CrashReport } from '#lib/ipc/bindings.js'
import { throwServerRequestError } from '#lib/error-messages/server-request.js'
import { forwardIpc } from './ipc-types'

export type { CrashReport }

export const checkPendingCrashReport = forwardIpc(() => commands.checkPendingCrashReport)

export const dismissCrashReport = forwardIpc(() => commands.dismissCrashReport)

/**
 * Sends the backend-owned pending report with this id, then deletes that same local file. A send
 * that doesn't land throws a `ServerRequestFailure` and keeps the file for the next launch.
 */
export async function sendCrashReport(reportId: string, email?: string): Promise<void> {
  const result = await commands.sendCrashReport(reportId, email ?? null)
  if (result.status === 'error') throwServerRequestError(result.error)
}
