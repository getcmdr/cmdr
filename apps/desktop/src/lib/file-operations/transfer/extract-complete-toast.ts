/**
 * What the completion toast says about an extract, which runs as a copy and isn't one to the person:
 * they picked an archive, and hear what came out of it by that archive's name.
 */

import { tString } from '#lib/intl/messages.svelte.js'
import { formatInteger } from '#lib/intl/number-format.js'
import { joinSentences } from '#lib/intl/sentence-join.js'

export interface ExtractOutcome {
  /** The archive's name, as a person reads it. */
  archiveName: string
  /** Files that landed. */
  landed: number
  /** Files that were at the destination already. A skip for another reason says so in its own line. */
  alreadyThere: number
  /** Whether the archive held no file at all, as far as this extract could tell. */
  foundNothing: boolean
}

/** ❗ `foundNothing` says no FILES, never that the archive is empty: one of empty folders alone counts none
 *  either, and its folders did land. */
export function composeExtractOutcome({ archiveName, landed, alreadyThere, foundNothing }: ExtractOutcome): string {
  if (foundNothing) return tString('transfer.extract.noFiles', { archiveName })
  const done = tString('transfer.extract.done', { archiveName, count: landed, countText: formatInteger(landed) })
  if (alreadyThere <= 0) return done
  const skipped = tString('transfer.extract.skipped', { count: alreadyThere, countText: formatInteger(alreadyThere) })
  return joinSentences([done, skipped])
}
