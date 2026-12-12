/**
 * What the clash prompt's "Compare contents" line shows, from the facts on the
 * clash and where its session's comparison stands (#778). Pure, so the rules
 * are pinned without rendering; `TransferConflictDialog.svelte` renders it.
 *
 * - **Offered only where it can say something.** Both sides must be plain files
 *   the engine can read (`comparable`, set by the backend), and their sizes must
 *   not already differ: two files of different sizes can't hold the same bytes,
 *   and the size line says so already.
 * - **The comparison must NAME this clash.** The session holds the latest
 *   comparison of the operation, which a moment ago may have been the previous
 *   clash's; anything that names another clash reads as never compared here.
 * - **A stop is not an answer**: a `cancelled` comparison offers the button again.
 */

import type { TransferRole } from '#lib/ipc/bindings.js'
import type { MessageKey } from '#lib/intl/keys.gen.js'
import type { ConflictCompareStatus } from '#lib/tauri-commands/index.js'

export type CompareView =
  /** Nothing to offer: not two readable files, or their sizes differ. */
  | { kind: 'unavailable' }
  /** The "Compare contents" button. */
  | { kind: 'idle' }
  | { kind: 'running'; bytesCompared: number; totalBytes: number | null }
  | { kind: 'same' }
  | { kind: 'differs' }
  | { kind: 'unreadable'; side: TransferRole }

export function compareViewFor(input: {
  comparable: boolean
  sizesDiffer: boolean
  conflictId: number
  status: ConflictCompareStatus | null
}): CompareView {
  if (!input.comparable || input.sizesDiffer) return { kind: 'unavailable' }
  const status = input.status
  if (status === null || status.conflictId !== input.conflictId) return { kind: 'idle' }
  const verdict = status.verdict
  if (verdict === null) {
    return { kind: 'running', bytesCompared: status.bytesCompared, totalBytes: status.totalBytes }
  }
  switch (verdict.type) {
    case 'cancelled':
      return { kind: 'idle' }
    case 'same':
      return { kind: 'same' }
    case 'differs':
      return { kind: 'differs' }
    case 'unreadable':
      return { kind: 'unreadable', side: verdict.side }
  }
}

/** The bar's fill, 0–1. An unknown or empty total reads as not started. */
export function compareFraction(view: { bytesCompared: number; totalBytes: number | null }): number {
  if (view.totalBytes === null || view.totalBytes <= 0) return 0
  return Math.min(1, view.bytesCompared / view.totalBytes)
}

/** The verdict's sentence, or `null` while there is none to say. */
export function compareVerdictKey(view: CompareView): MessageKey | null {
  switch (view.kind) {
    case 'same':
      return 'fileOperations.transferProgress.compareSame'
    case 'differs':
      return 'fileOperations.transferProgress.compareDiffers'
    case 'unreadable':
      return view.side === 'source'
        ? 'fileOperations.transferProgress.compareUnreadableNew'
        : 'fileOperations.transferProgress.compareUnreadableExisting'
    default:
      return null
  }
}
