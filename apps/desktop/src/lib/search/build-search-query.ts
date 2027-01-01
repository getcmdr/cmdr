/**
 * Builds the IPC payload for the `searchFiles` backend call.
 *
 * Search-only: Selection has its own JS matcher (no IPC round-trip) and an
 * independent helper. Layered on top of the core `QueryFilterState`'s
 * `buildBaseSearchQuery()` so the size + date predicates stay in one place;
 * this file only layers the Search-only fields, which live in the Search extras
 * module.
 */

import type { SearchQuery } from '#lib/tauri-commands/index.js'
import type { QueryFilterState } from '#lib/query-ui/query-filter-state.svelte.js'
import type { SearchExtrasState } from './search-extras-state.svelte'
import { MAX_LISTED_RESULTS } from '#lib/query-ui/result-paging.js'

/**
 * Builds a `SearchQuery` from the current Search state. AI mode goes through
 * `translateSearchQuery` first and then populates state before this is called.
 * The backend `patternType` is derived from `mode`: filename maps to words, regex
 * to regex. AI mode maps to glob, whose text is one piece of one name: what the
 * model is told a pattern means (`search-runners.ts` puts its pattern in).
 */
export function buildSearchQuery(core: QueryFilterState, extras: SearchExtrasState): SearchQuery {
  const q = core.buildBaseSearchQuery()
  if (core.getMode() === 'filename') q.patternType = 'words'
  if (!extras.getExcludeSystemDirs()) {
    q.excludeSystemDirs = false
  }
  if (extras.getCountOnly()) {
    q.countOnly = true
  }
  if (extras.getSkipIndex()) {
    q.skipIndex = true
    // Every row at once: a read of a big drive isn't kept in memory, so no later page could have them.
    q.limit = MAX_LISTED_RESULTS
  }
  return q
}
