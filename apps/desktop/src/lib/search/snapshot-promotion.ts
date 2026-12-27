/**
 * Promoting the current result set into a real pane view, and remembering the search
 * that produced it.
 *
 * "Show all in main window" (⌥⏎) mints a `SearchSnapshot`, stores it under a fresh
 * `search-results://<id>`, pins its refcount via `setLastAttemptId` so it survives the
 * moment before the pane's history push, hands a still-running walk over to
 * `walk-handoff.svelte.ts`, and persists the search. The caller closes the dialog and
 * routes the pane; everything above the wire stops here.
 */

import { addRecentSearch, type HistoryEntry, type SearchResultEntry } from '#lib/tauri-commands/index.js'
import type { LiveRunView } from '#lib/query-ui/query-stream.js'
import { fetchAllRows, fullRowQuery } from './snapshot-fill'
import type { RunInputs } from './search-extras-state.svelte'
import { getLastRun, getResults, getResultsVolumeId, getTotalCount, readRunInputs } from './search-state.svelte'
import {
  getOrCreate as createSnapshot,
  nextSnapshotId,
  setLastAttemptId,
  type SearchSnapshot,
} from './snapshot-store.svelte'
import { buildSnapshotLabel } from './snapshot-label'
import { handOffWalk } from './walk-handoff.svelte'

/**
 * Whether the next live run's first batch promotes itself into a pane. Quick find
 * (⌘⇧F) arms it because the user asked for results in the pane, not a dialog to
 * manage; the flag is one-shot so a later run in the same session can't inherit it.
 *
 * A module-level `let` rather than dialog state: its one consumer is an effect
 * already driven by `getResults()`, so nothing here needs to be reactive.
 */
let autoPromoteArmed = false

/** Arms the one-shot auto-promotion. Call before opening the dialog. */
export function armAutoPromote(): void {
  autoPromoteArmed = true
}

/** Consumes the one-shot auto-promotion: true at most once per `armAutoPromote()`. */
export function takeAutoPromote(): boolean {
  const armed = autoPromoteArmed
  autoPromoteArmed = false
  return armed
}

/** What the promotion produced, for the wrapper to route and to remember. */
export interface PanePromotion {
  /** The id the host routes the active pane to (`search-results://<id>`). */
  snapshotId: string
  /**
   * The run the pane is now being fed by, or `null` when nothing was still walking.
   * The dialog's close must NAME it (`releaseSearchIndex(handedOffRun)`), or the walk
   * dies the instant the pane appears and nothing anywhere reports it.
   */
  handedOffRunId: string | null
}

/**
 * Persists the search behind the results (`getLastRun`, ❌ never the bar, which may have
 * been edited since without a run) to recent searches. Called whenever the user acts on a
 * result, treating it as a signal-rich event worth remembering: "Show all in main
 * window" AND opening a single result ("Go to file"). Plain Enter / auto-apply runs
 * don't persist (they'd be keystroke noise). For AI mode the entry carries the
 * original natural-language prompt, not the translated pattern. Best-effort: a
 * persistence failure never blocks the open.
 *
 * A DEFAULTED scope is deliberately not persisted: `scope` is `''` until the user sets
 * one, so the entry records "wherever I was" rather than baking in a machine-specific
 * absolute path nobody chose. Replaying it later re-resolves against the pane you're
 * standing in then, which is what "search here" meant in the first place. It also keeps
 * the history dedupe key meaningful (one "report" entry, not one per folder visited).
 */
export function persistRecentSearch(run: RunInputs = getLastRun() ?? readRunInputs()): void {
  const historyEntry: HistoryEntry = {
    id: crypto.randomUUID(),
    timestamp: Date.now(),
    mode: run.mode,
    query: run.aiPrompt ?? run.query,
    filters: run.filters,
    scope: run.scope,
    caseSensitive: run.caseSensitive,
    excludeSystemDirs: run.excludeSystemDirs,
    resultCount: getTotalCount(),
  }
  void addRecentSearch(historyEntry).catch(() => {
    // Silent on history persistence failure: the open still proceeds.
  })
}

/**
 * Builds the stored record from the run behind the rows, over the volume they live on.
 * `entries` / `totalCount` are passed in rather than read here: they may be the fuller
 * set the index just answered with, not what the dialog is showing.
 */
function buildSnapshot(
  run: RunInputs,
  id: string,
  label: string,
  volumeId: string,
  entries: SearchResultEntry[],
  totalCount: number,
): SearchSnapshot {
  // `HistoryFilters` (IPC type) uses `number | null` for absent fields; the
  // snapshot store uses `number | undefined`. Coerce so `null` doesn't sneak
  // into the snapshot's runtime shape.
  const hf = run.filters
  const snapshotFilters = {
    ...(hf.sizeMin != null ? { sizeMin: hf.sizeMin } : {}),
    ...(hf.sizeMax != null ? { sizeMax: hf.sizeMax } : {}),
    // Snapshot date filters intentionally omitted: the search-results pane
    // doesn't need them post-run (the snapshot stores the matched paths
    // directly, not the date predicate).
  }
  return {
    id,
    query: run.query,
    mode: run.mode,
    filters: snapshotFilters,
    scope: run.scope,
    volumeId,
    caseSensitive: run.caseSensitive,
    excludeSystemDirs: run.excludeSystemDirs,
    entries,
    totalCount,
    createdAt: Date.now(),
    label,
    // Every snapshot opens in the engine's ranked order; a header click is what
    // ever puts it in another one (`snapshot-sort.svelte.ts`).
    sort: null,
  }
}

/**
 * Promotes the current results into a snapshot the host can open in a pane. Returns
 * `null` when there's nothing to promote (the button is disabled in that state, but a
 * keyboard path can still reach here).
 *
 * **The pane gets every hit, not the rows the dialog is showing.** The dialog asks for
 * 30; before minting the snapshot this asks the index the same question with the pane's
 * ceiling (`snapshot-fill.ts`), so promoting 112 matches opens 112 rows. That holds with
 * a live run too: the index answers for what it covers right away, and a still-running
 * walk appends on top and tops the pane up when it ends. The rows on screen are the
 * fallback, for an ask that fails or answers with no more than them.
 *
 * `getLiveRun` is the run the dialog is still following, if any: the ONE case where a
 * search outlives its dialog, because its rows are about to be on screen in a pane. Read
 * AFTER the index ask, so a walk that ended meanwhile isn't handed off. Everything after
 * the handoff — confirming the run is still live, the toast, the snapshot appends, the
 * top-up when the walk ends, handing the run back if the dialog reopens — belongs to
 * `walk-handoff.svelte.ts`.
 *
 * Everything here goes by the run the rows came from (`getLastRun`): the full-row ask, the
 * walk's top-up, the label, the stored record, and the recent search. The bar may have been
 * edited since without a run, and "all of these" is about these.
 */
export async function promoteResultsToPane(
  getLiveRun: () => { runId: string; view: LiveRunView } | null,
): Promise<PanePromotion | null> {
  const volumeId = getResultsVolumeId()
  // Rows and the volume they live on arrive in the same answer (the one-shot result, or
  // a live batch), so rows with no volume shouldn't exist. If they ever do, refusing
  // beats guessing `root` and pointing every action on them at the wrong drive.
  if (getResults().length === 0 || volumeId === null) return null

  // Read BEFORE the await below: the dialog stays open across it, and an auto-apply
  // landing meanwhile would otherwise promote rows the user never saw.
  const lastRun = getLastRun()
  const run: RunInputs = lastRun ?? readRunInputs()
  const label = buildSnapshotLabel(run)
  const shownRows = getResults()
  const shownTotal = getTotalCount()
  const fullQuery = lastRun && fullRowQuery(lastRun.payload)
  const full = fullQuery && shownRows.length < shownTotal ? await fetchAllRows(fullQuery) : null
  // Never take rows away from what the user is looking at.
  const rows = full && full.entries.length > shownRows.length ? full : { entries: shownRows, totalCount: shownTotal }
  const liveRun = getLiveRun()

  const id = nextSnapshotId()
  createSnapshot(id, buildSnapshot(run, id, label, volumeId, rows.entries, rows.totalCount))
  setLastAttemptId(id)

  const handedOffRunId = liveRun
    ? handOffWalk({ runId: liveRun.runId, snapshotId: id, label, view: liveRun.view, refillQuery: fullQuery })
    : null

  persistRecentSearch(run)

  return { snapshotId: id, handedOffRunId }
}
