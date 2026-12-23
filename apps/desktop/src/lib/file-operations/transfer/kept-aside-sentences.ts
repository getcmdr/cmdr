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
 *
 * What a synchronize run keeps of a type replacement (`replacementSentences`) reads the other way
 * round: the original is under its name, or its full replacement is, or something else took it, so
 * the news is why the run stopped, and where the rest is comes after it.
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

/** The reasons a copy or move leaves an original off its name for, against the ones a type replacement ends with. */
type OffItsName = Exclude<KeptAsideReason, 'replacementUnfinished' | 'nameTaken' | 'leftOfReplaced'>

/** The key each of those reasons' sentences hang off, in the order a mixed list says them: the one
 *  the person has to act on first. */
const REASON_FAMILIES: Record<OffItsName, string> = {
  folderTookName: 'originalsKeptAside',
  inUse: 'originalsKeptAside.inUse',
  replaceInterrupted: 'originalsKeptAside.replaceInterrupted',
}

/** A type replacement's parts, a sentence each, for the end of the message. */
export function replacementSentences(recovered: RecoveredOriginal[]): string[] {
  return recovered.flatMap((entry) => {
    const paths = { path: pathHtml(entry.path), keptAt: pathHtml(entry.keptAt) }
    if (entry.reason === 'replacementUnfinished') return [w('originalsKeptAside.replacementUnfinished', paths)]
    if (entry.reason === 'nameTaken') return [w('originalsKeptAside.nameTaken', paths)]
    if (entry.reason === 'leftOfReplaced') return [w('originalsKeptAside.leftOfReplaced', paths)]
    return []
  })
}

/** The entries a copy or move left off their own name, which `keptAsideSentences` is about. */
export function offTheirNames(recovered: RecoveredOriginal[]): RecoveredOriginal[] {
  return recovered.filter(({ reason }) => reason in REASON_FAMILIES)
}

/** The sentences for every reason among `recovered`, all of them off their names. */
export function keptAsideSentences(recovered: RecoveredOriginal[]): KeptAsideSentences {
  const groups = (Object.keys(REASON_FAMILIES) as OffItsName[])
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
