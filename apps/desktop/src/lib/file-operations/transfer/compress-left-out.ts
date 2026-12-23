/**
 * What a compress says it left out of the new archive: which items, and why. In the completion
 * toast and on the progress dialog's done state alike, moving or not, so nobody takes the archive
 * for a complete copy.
 */

import { formatNumber } from '#lib/file-explorer/selection/selection-info-utils.js'
import { formatConjunctionList } from '#lib/intl/list-format.js'
import { tString } from '#lib/intl/messages.svelte.js'
import type { LeftOutOfArchive, LeftOutReason } from '#lib/ipc/bindings.js'
import { shownName } from '#lib/path/escape.js'

/** The wording of each reason that has one. The others say nothing: the names have to do. */
const WHY: Record<LeftOutReason, 'link' | 'special' | 'both' | null> = {
  links: 'link',
  specialFiles: 'special',
  linksAndSpecialFiles: 'both',
  other: null,
}

/** "2 items aren’t in the archive: a and b." and why, or nothing when all of it went in. */
export function leftOutSentences(leftOut: LeftOutOfArchive | null | undefined): string[] {
  if (!leftOut || leftOut.itemCount <= 0) return []
  const { itemCount, names, reason } = leftOut
  const more = itemCount - names.length
  const listed = names.map(shownName)
  if (more > 0) {
    listed.push(tString('transfer.compress.leftOutMore', { countText: formatNumber(more), count: more }))
  }
  const sentences = [
    tString('transfer.compress.leftOut', {
      countText: formatNumber(itemCount),
      count: itemCount,
      names: formatConjunctionList(listed),
    }),
  ]
  const why = WHY[reason]
  if (why !== null) sentences.push(tString('transfer.compress.leftOutWhy', { reason: why }))
  return sentences
}
