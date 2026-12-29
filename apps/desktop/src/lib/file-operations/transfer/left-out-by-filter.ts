/**
 * What a finished copy says of the files "Only some files" left out (`copy-filter.svelte.ts`), in the
 * completion toast and on the progress dialog's done state alike. ❌ Never worded as skipped: a
 * skipped file already existed, and these were never part of the copy.
 */

import { tString } from '#lib/intl/messages.svelte.js'
import { formatInteger } from '#lib/intl/number-format.js'

/** "Your filter left out 88 files.", or nothing when it left out none. */
export function leftOutByFilterSentences(count: number | undefined): string[] {
  if (count === undefined || count <= 0) return []
  return [tString('transfer.leftOutByFilter', { count, countText: formatInteger(count) })]
}
