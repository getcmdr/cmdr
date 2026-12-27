/**
 * Two pure questions about what the bar and chips hold: is there anything to run, and does the
 * person need telling that Enter runs it. `query-runner.svelte.ts` and the dialog ask them.
 */

import type { QueryFilterState, SearchMode } from './query-filter-state.svelte'

/**
 * Whether the current state has anything runnable: a non-empty query OR an active filter
 * (size ≠ any, date ≠ any, or type ≠ both). The single source of truth for "is there a
 * session worth running?", shared by `executeQuery`'s guard, `scheduleSearch`'s gate chain,
 * the dialog's `runOnMount` effect, and its reopen re-run gate. Type counts: a
 * "Folders"-only Selection run is a valid filter-only query.
 *
 * An empty pattern WITH an active filter is deliberately RUNNABLE: `≥ 1 MB` with no glob
 * selects every file ≥ 1 MB (Selection's `hasActiveFilter()` + `buildMatchQuery` encode the
 * same rule; see `lib/selection-dialog/CLAUDE.md`). Only "nothing at all" is refused.
 */
export function hasRunnableQuery(state: QueryFilterState): boolean {
  return (
    state.getQuery().trim() !== '' ||
    state.getSizeFilter() !== 'any' ||
    state.getDateFilter() !== 'any' ||
    state.getTypeFilter() !== 'both'
  )
}

/**
 * "Press Enter to search" hint visibility:
 *   1. Inputs disabled → hide.
 *   2. Trimmed query is empty → hide.
 *   3. Query unchanged since last run → hide.
 *   4. AI mode (never auto-applies) OR setting off → show.
 */
export function shouldShowRunHint(input: {
  inputsDisabled: boolean
  query: string
  lastRunQuery: string | null
  mode: SearchMode
  autoApplyEnabled: boolean
}): boolean {
  if (input.inputsDisabled) return false
  const trimmed = input.query.trim()
  if (!trimmed) return false
  if (trimmed === (input.lastRunQuery ?? '').trim()) return false
  return input.mode === 'ai' || !input.autoApplyEnabled
}
