/**
 * How soon ⌘F searches once typing rests: almost at once, so the list follows the words as they're
 * typed. One letter matches most of a drive and is rarely the whole question, so it waits the shared
 * second for the next one.
 */

import { SEARCH_AUTO_APPLY_DEBOUNCE_MS } from '#lib/query-ui/query-filter-state.svelte.js'

export const SEARCH_WORD_DELAY_MS = 200

/** The wait for what the bar holds. Quotation marks and spaces aren't letters yet. */
export function searchAutoApplyDelayMs(query: string): number {
  const letters = query.match(/[^"\s]/gu)?.length ?? 0
  return letters >= 2 ? SEARCH_WORD_DELAY_MS : SEARCH_AUTO_APPLY_DEBOUNCE_MS
}
