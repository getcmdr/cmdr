/** What an operation had done already when it stopped, as a sentence for its error dialog. */

import type { TransferOperationType } from '#lib/file-explorer/types.js'
import type { ProgressAtStop } from '#lib/tauri-commands/index.js'
import { formatInteger } from '#lib/intl/number-format.js'
import { w } from './transfer-error-catalog'

/**
 * A permanent delete the OS stopped partway can't be undone, so the dialog says what's already
 * gone (ERR-RB2XQ). Nothing when nothing was, or for any other operation.
 */
export function deletedSoFar(op: TransferOperationType, progress: ProgressAtStop | null): string[] {
  if (op !== 'delete' || progress === null || progress.filesDone === 0) return []
  return [
    w('permissionDenied.deletedSoFar', {
      done: formatInteger(progress.filesDone),
      total: progress.filesTotal,
    }),
  ]
}

/** A move that stopped partway leaves what it took in its new place, whatever stopped it, so every one of its
 *  messages says how many. Nothing for a move that copies first: its originals are all still there. */
export function movedSoFar(op: TransferOperationType, progress: ProgressAtStop | null): string[] {
  const count = progress?.itemsMoved ?? 0
  return op === 'move' && count > 0 ? [w('movedSoFar', { count })] : []
}
