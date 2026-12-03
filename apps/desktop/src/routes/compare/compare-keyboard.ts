/**
 * The compare window's keys. Each is a registry command (`Compare window` scope,
 * `lib/commands/sources/compare-window.ts`), matched with `eventMatchesCommand` so a rebinding in
 * Settings moves it and an emptied list turns it off. ❌ Never raw key matching.
 */
import { eventMatchesCommand } from '#lib/shortcuts/index.js'

export type CompareKeyAction = 'nextChange' | 'prevChange'

/** What a keypress asks of the compare view, or `null` when it isn't one of the window's keys. */
export function compareKeyAction(e: KeyboardEvent): CompareKeyAction | null {
  if (eventMatchesCommand(e, 'compare.nextChange')) return 'nextChange'
  if (eventMatchesCommand(e, 'compare.prevChange')) return 'prevChange'
  return null
}
