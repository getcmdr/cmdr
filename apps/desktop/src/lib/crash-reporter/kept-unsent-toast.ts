/**
 * What a crash-report send says when the backend answered `keptUnsent`: this build (a dev build, an
 * E2E build, or a run under `CI`) doesn't send reports, so nothing left the machine and the report
 * stays on disk. ❌ Never the "sent" toast for that answer: it would claim a send that didn't happen.
 * Both send paths (the auto-send and the dialog) call this, so neither can word it differently.
 */
import { addToast } from '#lib/ui/toast/index.js'
import { tString } from '#lib/intl/messages.svelte.js'

/** Shares the sent toast's id, so one send never stacks both. */
export const CRASH_SEND_TOAST_ID = 'crash-report-sent'

export function sayKeptUnsent(): void {
  addToast(tString('crashReporter.keptUnsentToast'), { id: CRASH_SEND_TOAST_ID, level: 'info' })
}
