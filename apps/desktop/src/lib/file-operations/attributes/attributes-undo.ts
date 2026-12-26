/**
 * Undoing a finished Change attributes run from its completion toast: the operation log's undo
 * (`crates/cmdr-operation-log/DETAILS.md` § "An attributes change restores the exact prior
 * state"), then one honest sentence. Each item gets its prior attributes back only while it still
 * reads exactly what the run left; one changed since stays as it is, and the toast says so.
 *
 * No question first, like the trash's Undo (`../delete/trash-undo.ts`): it changes nothing but
 * attributes, puts back exactly what was there, and is itself journaled, so History undoes it too.
 */

import { undoOperations } from '#lib/tauri-commands/index.js'
import { formatInteger } from '#lib/intl/number-format.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { joinSentences } from '#lib/intl/sentence-join.js'
import { addToast, dismissToast, type NonErrorToastLevel } from '#lib/ui/toast/index.js'
import { getAppLogger } from '#lib/logging/logger.js'
import type { UndoReport } from '#lib/ipc/bindings.js'

const log = getAppLogger('fileOperations')

/** Stable, so pressing Undo twice can't stack two conversations about one undo. */
const ATTRIBUTES_UNDO_TOAST_ID = 'attributes-undo'

/** The dedup id of a run's completion toast (the one carrying Undo). */
export function attributesCompleteToastId(operationId: string): string {
  return `attributes-complete-${operationId}`
}

/** What a finished undo says, and how it colours itself: only a full restore is a success. */
export function attributesUndoMessage(report: UndoReport): { message: string; level: NonErrorToastLevel } {
  const stoppedEarly = report.operations.some((operation) => operation.stoppedEarly)
  if (report.restored === 0 && report.skipped === 0) {
    if (stoppedEarly) return { message: tString('operationLog.rollback.stoppedEarly'), level: 'info' }
    return { message: tString('fileOperations.attributes.undoUnavailable'), level: 'info' }
  }
  const sentences = [
    tString('fileOperations.attributes.undone', {
      count: report.restored,
      countText: formatInteger(report.restored),
    }),
  ]
  if (report.skipped > 0) {
    sentences.push(
      tString('fileOperations.attributes.undoKept', {
        count: report.skipped,
        countText: formatInteger(report.skipped),
      }),
    )
  }
  if (stoppedEarly) sentences.push(tString('operationLog.rollback.stoppedEarly'))
  const refused = report.operations.some((operation) => operation.refusal !== null)
  return {
    message: joinSentences(sentences),
    level: report.skipped > 0 || refused || stoppedEarly ? 'info' : 'success',
  }
}

/**
 * Run the undo and report it. It's a queued operation (it waits out anything working the same
 * volume), so a persistent toast says it's on its way until the answer replaces it.
 */
export async function runAttributesUndo(operationId: string): Promise<void> {
  addToast(tString('fileOperations.attributes.undoing'), {
    id: ATTRIBUTES_UNDO_TOAST_ID,
    level: 'info',
    dismissal: 'persistent',
  })
  try {
    const report = await undoOperations([operationId])
    log.info('Attributes undo for {operationId}: {restored} restored, {skipped} skipped', {
      operationId,
      restored: report.restored,
      skipped: report.skipped,
    })
    dismissToast(ATTRIBUTES_UNDO_TOAST_ID)
    const { message, level } = attributesUndoMessage(report)
    addToast(message, { level, timeoutMs: 7000 })
  } catch (error) {
    log.warn('Attributes undo for {operationId} did not run: {error}', { operationId, error })
    dismissToast(ATTRIBUTES_UNDO_TOAST_ID)
    addToast(tString('fileOperations.attributes.undoUnavailable'), { level: 'info', timeoutMs: 7000 })
  }
}
