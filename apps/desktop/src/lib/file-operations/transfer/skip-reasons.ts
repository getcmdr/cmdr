/**
 * Why a finished operation left items out, as one counted sentence per reason, from the engine's
 * typed tally (`WriteCompleteEvent.skipReasons`). Shared by the completion toast and the progress
 * dialog's done state, so both say the same. Pure, so each sentence is pinned by a test.
 *
 * A skip the engine has no reason for isn't here: on a copy or move that's a file that already
 * existed, which the outcome's own wording says (`unexplainedSkips` is how many).
 */

import { tString } from '#lib/intl/messages.svelte.js'
import { formatInteger } from '#lib/intl/number-format.js'
import type { MessageKey } from '#lib/intl/keys.gen.js'
import type { SkipReason, SkipReasonCount } from '#lib/ipc/bindings.js'

/** What a person hears, which is coarser than the engine's reasons. */
type SkipSentence =
  | 'changed'
  | 'sourceGone'
  | 'unverifiable'
  | 'unfinished'
  | 'folderNotEmpty'
  | 'nameRefused'
  | 'alsoPicked'
  | 'linkToDestination'
  | 'brokenLink'
  | 'linkLoop'
  | 'linkNotHeld'
  | 'protected'
  | 'linkNotFollowed'
  | 'noContent'

/** Each sentence, in the order they're said: what the person may want to look at again first, then
 *  what stays the same however often they try. */
const SENTENCE_KEYS: Record<SkipSentence, MessageKey> = {
  changed: 'transfer.skipReason.changed',
  sourceGone: 'transfer.skipReason.sourceGone',
  unverifiable: 'transfer.skipReason.unverifiable',
  unfinished: 'transfer.skipReason.unfinished',
  folderNotEmpty: 'transfer.skipReason.folderNotEmpty',
  nameRefused: 'transfer.skipReason.nameRefused',
  alsoPicked: 'transfer.skipReason.alsoPicked',
  linkToDestination: 'transfer.skipReason.linkToDestination',
  brokenLink: 'transfer.skipReason.brokenLink',
  linkLoop: 'transfer.skipReason.linkLoop',
  linkNotHeld: 'transfer.skipReason.linkNotHeld',
  protected: 'transfer.skipReason.protected',
  linkNotFollowed: 'transfer.skipReason.linkNotFollowed',
  noContent: 'transfer.skipReason.noContent',
}

/** The sentence for each reason, or `null` for one no finished operation reports here. Exhaustive, so a new reason can't go unsaid by accident. */
const SENTENCE_FOR: Record<SkipReason, SkipSentence | null> = {
  // The source changed, or the other side did: either way, not what the person reviewed.
  drift: 'changed',
  targetChanged: 'changed',
  sourceGone: 'sourceGone',
  unverifiablePrecondition: 'unverifiable',
  dirNotEmpty: 'folderNotEmpty',
  nameRefused: 'nameRefused',
  alsoPicked: 'alsoPicked',
  linkToDestination: 'linkToDestination',
  brokenLink: 'brokenLink',
  linkLoop: 'linkLoop',
  linkNotHeld: 'linkNotHeld',
  protected: 'protected',
  linkNotFollowed: 'linkNotFollowed',
  // A synchronize or a batch rename couldn't carry it out. An undo words it on its own
  // (`operationLog.skipReason.failed`).
  failed: 'unfinished',
  noContent: 'noContent',
  // A move that left Locked items says so in a sentence of its own, counted as the person picked
  // them (`transfer.lockedSkipped`), so they need none here (`SAID_ELSEWHERE`).
  locked: null,
  // “Move into the archive” says what it kept in sentences of its own (`appearedDuringMove`), and
  // a trash that kept a changed file says nothing about it (`packed_trash.rs`).
  originalKept: null,
  // Only an undo reports these, in its own words (`operationLog.skipReason.*`).
  restoreTargetOccupied: null,
  alreadyGone: null,
  vanished: null,
  originalGone: null,
  keptOriginalGone: null,
  inUse: null,
  movedCopyInUse: null,
  movedCopyStays: null,
  bothKept: null,
  homeChanged: null,
  movedCopyChanged: null,
  movedCopyHoldsMore: null,
  unreadablePath: null,
}

/** The reasons another sentence of the outcome says, so they explain a skip and get none here. */
const SAID_ELSEWHERE: ReadonlySet<SkipReason> = new Set<SkipReason>(['locked', 'originalKept'])

/** How many items each sentence counts: several reasons may share one. */
function countsBySentence(reasons: readonly SkipReasonCount[]): Map<SkipSentence, number> {
  const counts = new Map<SkipSentence, number>()
  for (const { reason, count } of reasons) {
    const sentence = SENTENCE_FOR[reason]
    if (sentence !== null && count > 0) counts.set(sentence, (counts.get(sentence) ?? 0) + count)
  }
  return counts
}

/** One sentence per reason that left anything out; none without one. */
export function skipReasonSentences(reasons: readonly SkipReasonCount[] | null | undefined): string[] {
  const counts = countsBySentence(reasons ?? [])
  return (Object.keys(SENTENCE_KEYS) as SkipSentence[]).flatMap((sentence) => {
    const count = counts.get(sentence)
    return count === undefined ? [] : [tString(SENTENCE_KEYS[sentence], { count, countText: formatInteger(count) })]
  })
}

/** How many of `filesSkipped` no sentence explains, here or elsewhere in the outcome. */
export function unexplainedSkips(filesSkipped: number, reasons: readonly SkipReasonCount[] | null | undefined): number {
  let explained = 0
  for (const count of countsBySentence(reasons ?? []).values()) explained += count
  for (const { reason, count } of reasons ?? []) if (SAID_ELSEWHERE.has(reason)) explained += count
  return Math.max(0, filesSkipped - explained)
}
