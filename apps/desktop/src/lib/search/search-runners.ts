/**
 * The two paths a Search run can take, and the one query builder they share.
 *
 * `runQuery` is the one-shot index answer the auto-apply DEBOUNCE takes; `streamingSource`
 * is every run the user asked for, which walks ground the index doesn't cover (Decision 7 —
 * a debounced live walk would start and abandon a walk per keystroke). Both build their
 * payload with `buildRunQuery`, or an auto-applied answer and an Enter-run one could differ
 * for reasons nobody could see.
 *
 * Both also write the coverage note and the hidden-in-boring-folders count, and both
 * always belong to the run on screen:
 * filled from the answer, and cleared when a run fails or the rows go. Analytics rides along the same edges
 * (`search-run-tracking.ts`).
 */

import { searchFiles, parseSearchScope, type SearchQuery, type SearchResult } from '#lib/tauri-commands/index.js'
import type { LiveRunView, QueryStreamSource } from '#lib/query-ui/query-stream.js'
import type { QueryAnswer, QueryPage } from '#lib/query-ui/result-paging.js'
import { coverageNoteFrom, coverageNoteFromRun } from './coverage-note'
import { createLiveSearchSource } from './live-search-source'
import { rankLiveResults } from './live-ranking'
import { readSearchText } from './search-tags'
import { createSearchRunTracker } from './search-run-tracking'
import {
  buildSearchQuery,
  getCaseSensitive,
  getLastAiPattern,
  getLastAiPatternKind,
  getMode,
  getQuery,
  getLastRun,
  getScope,
  readRunInputs,
  setCoverageNote,
  setHiddenInSystemDirs,
  setLastRun,
  setResultsVolumeId,
} from './search-state.svelte'

/**
 * Builds the run's payload: the bar + filters + AI pattern off the Search state via
 * `buildSearchQuery()`, plus the scope, whose parse is async and so can't live in there.
 *
 * `defaultScopePath` is where the run goes when the scope box is empty. An EMPTY box isn't
 * "everywhere": a search covers one volume at most, and the default rung of that ladder is
 * the focused pane's current folder, resolved at run time so it follows the pane.
 */
export async function buildRunQuery(defaultScopePath: string): Promise<SearchQuery> {
  const query = buildSearchQuery()
  // After an AI translation, the bar still shows the user's natural-language
  // prompt. The actual search must run against the AI's produced pattern, not
  // the prompt. Same for any AI-mode search where the user kept a pattern around.
  if (getMode() === 'ai') {
    const aiPattern = getLastAiPattern()
    const aiKind = getLastAiPatternKind()
    query.namePattern = aiPattern && aiPattern.trim() ? aiPattern : null
    query.patternType = aiKind === 'regex' ? 'regex' : 'glob'
  }
  const text = readSearchText(query.namePattern ?? '', getMode())
  query.namePattern = text.name || null
  if (text.tags.length > 0) query.tags = text.tags
  const scopeStr = getScope().trim()
  if (scopeStr) {
    const parsed = await parseSearchScope(scopeStr)
    if (parsed.includePaths.length > 0) query.includePaths = parsed.includePaths
    if (parsed.excludePatterns.length > 0) query.excludeDirNames = parsed.excludePatterns
  } else {
    query.includePaths = [defaultScopePath]
  }
  return query
}

export interface SearchRunnersDeps {
  /**
   * Where a run lands when the user hasn't set a scope. Read per run rather than captured,
   * so it follows the focused pane instead of freezing at dialog-open time.
   */
  getDefaultScopePath: () => string
  /**
   * The live run in flight and where it has got to, for the one thing Search does with a
   * run the dialog is finished with: handing it to a pane (`walk-handoff.svelte.ts`).
   */
  onRunState: (state: { runId: string; view: LiveRunView } | null) => void
  /** An index answer (the auto-apply debounce) is replacing whatever the dialog showed. */
  onIndexRun?: () => void
}

export interface SearchRunners {
  /** The one-shot index answer, in one promise. QueryDialog's `runQuery`. */
  runQuery: (page: QueryPage) => Promise<QueryAnswer>
  /**
   * The last run's payload asked of the index again for more rows: QueryDialog's
   * `loadMore`. The payload is the one the run SENT, so a bar or chip edited since without
   * re-running can't splice another question's rows in, and it repeats none of a run's
   * side effects (the coverage note, analytics). The record lives with the results
   * (`getLastRun`), so a reopened dialog pages them too. `null` when no run is behind the list.
   */
  loadMore: (page: QueryPage) => Promise<QueryAnswer | null>
  /** The bar emptied: the results are gone, and an answer still out is no longer theirs. */
  forgetLastRun: () => void
  /** The index's half, then a walk over what it can't answer for. QueryDialog's `streamingSource`. */
  streamingSource: QueryStreamSource
}

export function createSearchRunners(deps: SearchRunnersDeps): SearchRunners {
  const tracker = createSearchRunTracker()
  /**
   * Bumped as a run starts and as the bar empties, so only the newest run records itself:
   * building a payload and answering it are both async, and can finish out of order.
   */
  let runSeq = 0
  /** The index ask that's out, if any. Settles with it, and never rejects. */
  let asking: Promise<void> | null = null

  /**
   * Asks the index once the ask before is back, or not at all (`null`) when a newer run started
   * meanwhile. A scan can't be stopped and can take longer than the pause that starts the next one, so
   * without this, typing on a big drive would leave a scan behind per word.
   */
  async function askInTurn(query: SearchQuery, seq: number): Promise<SearchResult | null> {
    if (asking) await asking
    if (seq !== runSeq) return null
    const answer = searchFiles(query)
    const settled = answer.then(
      () => {},
      () => {},
    )
    asking = settled
    try {
      return await answer
    } finally {
      if (asking === settled) asking = null
    }
  }

  /**
   * The coverage note and the hidden count belong to the rows on screen, so they stay as long
   * as those do (while typing, until the next answer) and go when they go.
   */
  function forgetNotes(): void {
    setCoverageNote(null)
    setHiddenInSystemDirs(0)
  }

  async function runSearch(page: QueryPage): Promise<QueryAnswer> {
    // An index answer replaces whatever live run the dialog was following: its rows are
    // about to leave the screen, so it's no longer the run "Open in pane" may hand off.
    streamingSource.forgetRun()
    deps.onIndexRun?.()
    runSeq += 1
    const seq = runSeq
    const inputs = readRunInputs()
    let query: SearchQuery
    let result: SearchResult | null
    try {
      query = { ...(await buildRunQuery(deps.getDefaultScopePath())), limit: page.limit }
      result = await askInTurn(query, seq)
    } catch (err) {
      if (seq === runSeq) forgetNotes()
      throw err
    }
    // A newer run owns the note and the rows by now; the dialog drops this answer too.
    if (result === null || seq !== runSeq) return { entries: [], totalCount: 0 }
    // With the answer, not the ask: until it lands (or when it throws) the previous run's
    // rows are still the ones on screen.
    setLastRun({ ...inputs, payload: query })
    // Ahead of the rows reaching the dialog: anything that acts on one needs its volume.
    setResultsVolumeId(result.targetVolumeId ?? null)
    // Coverage honesty: an empty answer with a structural reason says so, instead of
    // reading as "nothing matched" (`search/DETAILS.md` § Honesty).
    setCoverageNote(coverageNoteFrom(result))
    setHiddenInSystemDirs(result.hiddenInSystemDirs ?? 0)
    tracker.autoAppliedRun(result)
    return { entries: result.entries, totalCount: result.totalCount }
  }

  const streamingSource = createLiveSearchSource({
    buildQuery: async () => {
      runSeq += 1
      const seq = runSeq
      const inputs = readRunInputs()
      const query = await buildRunQuery(deps.getDefaultScopePath())
      // With the ask: a live run's list starts empty and grows from this question alone.
      if (seq === runSeq) setLastRun({ ...inputs, payload: query })
      return query
    },
    onRunState: deps.onRunState,
    onRowsVolume: setResultsVolumeId,
    onCoverage: (coverage) => {
      setCoverageNote(coverage === null ? null : coverageNoteFromRun(coverage))
      setHiddenInSystemDirs(coverage?.hiddenInSystemDirs ?? 0)
      // `null` is a run STARTING, and it's the run's clock edge as well as the note's:
      // a small folder's whole run can be emitted before the invoke returns.
      if (coverage === null) tracker.liveRunStarting()
      else tracker.liveRunEnded(coverage)
    },
    rank: (entries) =>
      rankLiveResults(entries, {
        query: readSearchText(getMode() === 'ai' ? (getLastAiPattern() ?? getQuery()) : getQuery(), getMode()).name,
        mode: getMode(),
        caseSensitive: getCaseSensitive(),
      }),
  })

  async function loadMore(page: QueryPage): Promise<QueryAnswer | null> {
    const lastRun = getLastRun()
    if (!lastRun) return null
    const result = await searchFiles({ ...lastRun.payload, limit: page.limit })
    return { entries: result.entries, totalCount: result.totalCount }
  }

  return {
    runQuery: runSearch,
    loadMore,
    forgetLastRun: () => {
      runSeq += 1
      setLastRun(null)
      forgetNotes()
    },
    streamingSource,
  }
}
