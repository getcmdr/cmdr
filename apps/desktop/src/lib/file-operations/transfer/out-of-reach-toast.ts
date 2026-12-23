/**
 * The warning beside a finished operation that couldn't reach some items: a mounted share or a USB
 * stick can list two items under one name, and only one of the two opens from this computer
 * (`crates/cmdr-operations/DETAILS.md` § "Two files under one listed name"). What stayed may be
 * the only copy, so the person hears which item it is, why, and how to reach it.
 */

import { formatNumber } from '#lib/file-explorer/selection/selection-info-utils.js'
import { formatConjunctionList } from '#lib/intl/list-format.js'
import { joinSentences } from '#lib/intl/sentence-join.js'
import { tString } from '#lib/intl/messages.svelte.js'
import type { OutOfReach, OutOfReachItems } from '#lib/ipc/bindings.js'
import type { TransferOperationType } from '#lib/file-explorer/types.js'
import { shownName } from '#lib/path/escape.js'

/** How the warning is raised: until the person closes it, since it asks something of them. */
export const OUT_OF_REACH_TOAST = { level: 'warn', dismissal: 'persistent' } as const

interface Counts {
  filesProcessed: number
  filesSkipped: number
}

/** The counts without what couldn't be reached, which the engine counts as skipped: the skip
 *  wordings say a file was at the destination already, and these never were. */
export function countsWithinReach(input: Counts & { outOfReach?: OutOfReach | null }): Counts {
  const { filesProcessed, filesSkipped, outOfReach } = input
  const left = (outOfReach?.unreached?.itemCount ?? 0) + (outOfReach?.namesTaken?.itemCount ?? 0)
  const counted = Math.min(left, filesSkipped)
  return { filesProcessed: Math.max(0, filesProcessed - counted), filesSkipped: filesSkipped - counted }
}

/** The warning, or `null` when everything was in reach. */
export function composeOutOfReachToast(
  operationType: TransferOperationType,
  outOfReach: OutOfReach | null | undefined,
): string | null {
  if (!outOfReach) return null
  const { unreached, namesTaken } = outOfReach
  const sentences: string[] = []
  // What a delete, a trash, or a move leaves stays with its folder; a copy or an archive lacks it.
  const stays = operationType === 'delete' || operationType === 'trash' || operationType === 'move'
  if (unreached) {
    sentences.push(tString(stays ? 'transfer.outOfReach.stayed' : 'transfer.outOfReach.leftOut', itemParams(unreached)))
  }
  if (namesTaken) sentences.push(tString('transfer.outOfReach.taken', itemParams(namesTaken)))
  if (sentences.length === 0) return null
  return joinSentences([...sentences, tString('transfer.outOfReach.tip')])
}

/** The named items as one phrase, closing with how many more there are. */
function itemParams({ itemCount, named }: OutOfReachItems): { items: string; count: number; countText: string } {
  const items = named.map((item) =>
    tString('transfer.outOfReach.item', { name: shownName(item.name), folderName: shownName(item.folderName) }),
  )
  const more = itemCount - named.length
  if (more > 0) items.push(tString('transfer.outOfReach.more', { countText: formatNumber(more) }))
  return { items: formatConjunctionList(items), count: itemCount, countText: formatNumber(itemCount) }
}
