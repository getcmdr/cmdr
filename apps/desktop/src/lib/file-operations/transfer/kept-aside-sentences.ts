/**
 * The sentences an `originals_kept_aside` failure opens with: where the user's
 * originals are, and what happens to them next. The caller appends the cause's
 * own message and suggestion.
 *
 * The typed `reason` on each original picks the set (❌ never the cause's words):
 * a folder that took the name needs the person to rename it back, while one the
 * share interrupted, or something else still held, is put back by Cmdr's own sweep
 * (the in-flight ledger, on the share's next arrival, a listing of its folder, or the
 * next launch). A list with several reasons says each one's sentences in turn.
 */

import { joinSentences } from '#lib/intl/sentence-join.js'
import type { KeptAsideReason } from '#lib/ipc/bindings.js'
import type { RecoveredOriginal } from '#lib/file-explorer/types.js'
import { pathHtml } from './path-html.js'
import { w } from './transfer-error-catalog'

export interface KeptAsideSentences {
  /** Where the originals are, opening the message. */
  moved: string
  /** What happens next, opening the suggestion. */
  next: string
}

/** The key each reason's sentences hang off, in the order a mixed list says them: the one the
 *  person has to act on first. */
const REASON_FAMILIES: Record<KeptAsideReason, string> = {
  folderTookName: 'originalsKeptAside',
  inUse: 'originalsKeptAside.inUse',
  replaceInterrupted: 'originalsKeptAside.replaceInterrupted',
}

/** The sentences for every reason among `recovered`. */
export function keptAsideSentences(recovered: RecoveredOriginal[]): KeptAsideSentences {
  const groups = (Object.keys(REASON_FAMILIES) as KeptAsideReason[])
    .map((reason) => ({ family: REASON_FAMILIES[reason], kept: recovered.filter((one) => one.reason === reason) }))
    .filter((group) => group.kept.length > 0)
    .map((group) => sentencesOf(group.family, group.kept))
  return {
    moved: joinSentences(groups.map((group) => group.moved)),
    next: joinSentences(groups.map((group) => group.next)),
  }
}

/** One reason's sentences: they name the one original, and count several. */
function sentencesOf(family: string, kept: RecoveredOriginal[]): KeptAsideSentences {
  const one = kept.length === 1 ? kept[0] : undefined
  if (one === undefined) {
    return { moved: w(`${family}.message.many`, { count: kept.length }), next: w(`${family}.suggestion.many`) }
  }
  const keptAt = pathHtml(one.keptAt)
  return {
    moved: w(`${family}.message.one`, { path: pathHtml(one.path), keptAt }),
    next: w(`${family}.suggestion.one`, { keptAt }),
  }
}
