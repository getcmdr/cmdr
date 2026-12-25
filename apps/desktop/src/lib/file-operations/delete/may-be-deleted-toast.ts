/**
 * The warning after a trash that Windows reported done without naming an item in the Recycle
 * Bin, so it may be deleted for good (`crates/cmdr-operations/src/trash_landing.rs`). It names the
 * items, since the person has to go and look for them, and stays until closed. Raised once, when
 * the operation ends; the operation log says the rest beside the missing undo.
 */

import type { MayBeDeletedItems } from '#lib/ipc/bindings.js'
import { formatNumber } from '#lib/file-explorer/selection/selection-info-utils.js'
import { formatConjunctionList } from '#lib/intl/list-format.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { shownName } from '#lib/path/escape.js'
import { lastName } from '#lib/path/grammar.js'
import { addToast } from '#lib/ui/toast/index.js'

/** What happened, to which items, and where to look. */
export function composeMayBeDeletedMessage({ itemCount, paths }: MayBeDeletedItems): string {
  const names = paths.map((path) => shownName(lastName(path)))
  const more = itemCount - names.length
  if (more > 0) {
    names.push(tString('transfer.compress.leftOutMore', { countText: formatNumber(more), count: more }))
  }
  return tString('fileOperations.trash.mayBeGone', { names: formatConjunctionList(names), count: itemCount })
}

/** Raises the warning, or nothing for the ordinary ending. Two views can hear one ending (a
 *  background trash someone opened from the queue), so the items are the toast's id. */
export function raiseMayBeDeletedToast(items: MayBeDeletedItems | null): void {
  if (items === null || items.itemCount <= 0) return
  addToast(composeMayBeDeletedMessage(items), {
    level: 'warn',
    dismissal: 'persistent',
    id: `may-be-deleted:${String(items.itemCount)}:${items.paths.join('|')}`,
  })
}
