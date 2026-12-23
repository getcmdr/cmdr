import type { DirectoryDiffBatch } from '../../types'

export interface RowStateToken {
  listingId: string
  generation: number
  sequence: number
  workGeneration: number
  includeHidden: boolean
}

/**
 * What can hold a pane's rows unsettled, as `unsettledBy` names it for the log line a refused
 * press leaves (ERR-VC6Q7: five F6 refusals with an idle backend, and nothing said why).
 * `operation` is an operation's selection snapshot or a pending rename cursor; `diffGap` a
 * buffered diff whose predecessor hasn't arrived; `viewChange` a sort, filter, or hidden-files
 * switch still in flight.
 */
export type RowsUnsettledBy =
  | 'disposed'
  | 'notInitialized'
  | 'loading'
  | 'noListing'
  | 'viewChange'
  | 'asyncWork'
  | 'operation'
  | 'diffGap'
  | 'hiddenMismatch'

/** The typed refusal a view-change request threw (a `ListingLookupFailure`'s, or a bare typed one), if any. */
function refusalTypeOf(error: unknown): string | undefined {
  const refusal = error as { type?: string; failure?: { type?: string } }
  return refusal.failure?.type ?? refusal.type
}

/**
 * The last row revision handed out, in any pane or tab. A row number passed back with an old one
 * must never match by chance, and a tab switch rebuilds the pane, so one count serves them all. It
 * starts at the clock: an agent can outlive the app, and the next run's revisions are higher.
 */
let lastRevision = Date.now()

/** Whether applying `batch` can put another file on some row. A file that changed in place can't. */
function movesRows(batch: DirectoryDiffBatch): boolean {
  return batch.effectiveSortBy !== null || batch.changes.some((change) => change.type !== 'modify')
}

/** Whether every row of `before` is still the same file in `now`, which may have grown at the end. */
function keepsRows(before: readonly ResultRow[] | undefined, now: readonly ResultRow[] | undefined): boolean {
  if (before === now) return true
  if (!before || !now || now.length < before.length) return false
  return before.every((row, at) => row.path === now[at].path)
}

/** One search result, as much of it as telling rows apart takes. */
interface ResultRow {
  path: string
}

/** One owner for the pane's applied row space, reconfiguration queue, and async continuations. */
export function createPaneRowState(deps: {
  getListingId: () => string
  getLoading: () => boolean
  getOperationActive: () => boolean
  getIncludeHidden?: () => boolean
  onReconfigure?: () => void
  /** Whether a `..` row pushes every PANE row number up by one. */
  getHasParent?: () => boolean
  /** The search results a pane shows in place of a listing, whose rows no diff announces. */
  getResultRows?: () => readonly ResultRow[] | undefined
}) {
  let sequence = 0
  /** Counts the moves of this pane's rows: a listing starting or landing, a view change landing, a diff. */
  let rowMoves = 0
  let revision: { of: readonly unknown[]; results: readonly ResultRow[] | undefined; number: number } | undefined
  let generation = 0
  let lifetime = 0
  let workGeneration = 0
  let initialized = false
  let disposed = false
  // `pendingViews`, `asyncWork`, and `queue` belong to the CURRENT `lifetime` (one listing):
  // `reset` starts them over, and work taken in an earlier lifetime releases only its own.
  // ❌ Never let them carry across a reset: a lookup or re-sort still out for the folder the
  // pane left would hold the new folder's rows, refusing F5/F6 there with nothing happening.
  let pendingViews = 0
  let asyncWork = 0
  let appliedHidden: boolean | undefined
  let queue = Promise.resolve()
  const buffered = new Map<number, DirectoryDiffBatch>()
  let applyBatch: (batch: DirectoryDiffBatch) => undefined | (() => void) = () => {}
  /** Callers of `whenReady` still waiting, each answered once with `true` (settled) or `false`. */
  const readyWaiters = new Set<(ready: boolean) => void>()

  /** Every condition holding the rows right now, in a fixed order; empty means settled. */
  function unsettledBy(): RowsUnsettledBy[] {
    const holding: RowsUnsettledBy[] = []
    if (disposed) holding.push('disposed')
    if (!initialized) holding.push('notInitialized')
    if (deps.getLoading()) holding.push('loading')
    if (deps.getListingId() === '') holding.push('noListing')
    if (pendingViews > 0) holding.push('viewChange')
    if (asyncWork > 0) holding.push('asyncWork')
    if (deps.getOperationActive()) holding.push('operation')
    if (buffered.size > 0) holding.push('diffGap')
    if (appliedHidden !== undefined && deps.getIncludeHidden && appliedHidden !== deps.getIncludeHidden()) {
      holding.push('hiddenMismatch')
    }
    return holding
  }

  function isReady(): boolean {
    return unsettledBy().length === 0
  }

  /** Answers every `whenReady` waiter once the rows are settled, or `false` once the pane is gone. */
  function notifyReadiness(): void {
    if (readyWaiters.size === 0) return
    if (!disposed && !isReady()) return
    const answer = !disposed
    for (const answerWaiter of [...readyWaiters]) answerWaiter(answer)
  }

  function drain(): void {
    if (!initialized || disposed || deps.getLoading()) return
    for (const [start, batch] of buffered) if (batch.sequence <= sequence) buffered.delete(start)
    let effects: undefined | (() => void) = undefined
    for (;;) {
      const next = buffered.get(sequence)
      if (!next) break
      buffered.delete(sequence)
      effects = applyBatch(next)
      sequence = next.sequence
      if (movesRows(next)) rowMoves++
    }
    // Preserve each coordinate transformation without fetching the UI once per file.
    if (typeof effects === 'function') effects()
    notifyReadiness()
  }

  function capture(): RowStateToken {
    return {
      listingId: deps.getListingId(),
      generation,
      sequence,
      workGeneration,
      includeHidden: appliedHidden ?? deps.getIncludeHidden?.() ?? true,
    }
  }

  function matches(token: RowStateToken): boolean {
    return (
      !disposed &&
      token.listingId === deps.getListingId() &&
      token.generation === generation &&
      token.sequence === sequence &&
      token.workGeneration === workGeneration
    )
  }

  /**
   * Names the rows on screen: the same number means the same files at the same row numbers. What an
   * agent passes back with a row number (#2284). ❗ Only `rowMoves` may count here, ❌ never
   * `generation` (it moves as a view change STARTS, with the old rows still up), `sequence` (a
   * download growing moves it), or anything a cursor or selection write touches. Search results that
   * only grow at the end keep theirs: a search can run for minutes, and nothing it found moved.
   */
  function getRevision(): number {
    const of = [deps.getListingId(), rowMoves, deps.getHasParent?.()]
    const results = deps.getResultRows?.()
    const last = revision
    const stands = last && of.every((part, at) => part === last.of[at]) && keepsRows(last.results, results)
    revision = { of, results, number: stands ? last.number : ++lastRevision }
    return revision.number
  }

  return {
    getSequence: () => sequence,
    getGeneration: () => generation,
    getRevision,
    isReady,
    unsettledBy,
    /**
     * Resolves `true` the moment the rows are settled (at once if they already are), or
     * `false` after `timeoutMs` or once the pane is disposed. Event-driven: every transition
     * that can settle the rows calls `notifyReadiness`, and the pane calls `recheck` when one
     * of the outside conditions `isReady` reads (loading, an operation's snapshot) changes.
     */
    whenReady(timeoutMs: number): Promise<boolean> {
      if (isReady()) return Promise.resolve(true)
      if (disposed || timeoutMs <= 0) return Promise.resolve(false)
      return new Promise<boolean>((resolve) => {
        const answer = (ready: boolean) => {
          readyWaiters.delete(answer)
          clearTimeout(timer)
          resolve(ready)
        }
        const timer = setTimeout(() => {
          answer(false)
        }, timeoutMs)
        readyWaiters.add(answer)
      })
    },
    /** An outside condition `isReady` reads may have changed; answer any waiter it settles. */
    recheck: notifyReadiness,
    capture,
    matches,
    invalidateWork: () => {
      workGeneration++
    },
    beginAsyncWork() {
      asyncWork++
      const myLifetime = lifetime
      let ended = false
      return () => {
        if (!ended) {
          ended = true
          if (lifetime === myLifetime) asyncWork--
          notifyReadiness()
        }
      }
    },
    reset() {
      deps.onReconfigure?.()
      generation++
      rowMoves++
      lifetime++
      workGeneration++
      sequence = 0
      appliedHidden = deps.getIncludeHidden?.()
      initialized = false
      buffered.clear()
      pendingViews = 0
      asyncWork = 0
      queue = Promise.resolve()
    },
    setSequence(value: number) {
      sequence = value
    },
    initialize() {
      if (!initialized) rowMoves++
      initialized = true
      if (pendingViews === 0) drain()
      notifyReadiness()
    },
    setBatchApplier(applier: (batch: DirectoryDiffBatch) => undefined | (() => void)) {
      applyBatch = applier
    },
    receive(batches: DirectoryDiffBatch[]) {
      for (const batch of batches) if (batch.sequence > sequence) buffered.set(batch.fromSequence, batch)
      if (pendingViews === 0) drain()
    },
    /**
     * Gate immediately, serialize requests, recapture rows after every typed changed refusal.
     * Generic over the answer (a re-sort's `ResortResult`, a filter's own), which only has
     * to name the revision it's at.
     */
    changeView<Answer extends { sequence: number }>(input: {
      request: (token: RowStateToken) => Promise<Answer>
      install: (result: Answer) => undefined | (() => void)
      isCurrent?: () => boolean
      includeHidden?: boolean
      /**
       * Send the request now instead of behind the queued ones. For a request that REPLACES a
       * held one: a re-sort waits on the backend until tags settle, and the backend ends that wait
       * only when the newer re-sort reaches it (a typed `superseded` for the waiting call), so
       * queueing the newer one behind it would deadlock until the tags finished. Later requests
       * still wait for both.
       */
      jumpQueue?: boolean
    }): Promise<boolean> {
      deps.onReconfigure?.()
      generation++
      workGeneration++
      pendingViews++
      const myLifetime = lifetime
      const listingId = deps.getListingId()
      const current = () =>
        !disposed && lifetime === myLifetime && deps.getListingId() === listingId && (input.isCurrent?.() ?? true)
      const gate = input.jumpQueue ? Promise.resolve() : queue
      const run = gate
        .then(async () => {
          if (!current() || !initialized || deps.getLoading()) return false
          for (let attempt = 0; attempt < 5; attempt++) {
            try {
              const result = await input.request(capture())
              if (!current()) return false
              const effects = input.install(result)
              // The backend counts up whenever it moves rows, so the same count is the same rows: the
              // hidden-files check every landing folder makes, or a filter it refused.
              if (result.sequence !== sequence) rowMoves++
              sequence = result.sequence
              if (input.includeHidden !== undefined) appliedHidden = input.includeHidden
              if (typeof effects === 'function') effects()
              drain()
              return true
            } catch (error) {
              if (!current()) return false
              const refusalType = refusalTypeOf(error)
              // A re-sort that waited for tags and was replaced by a newer one: the newer one
              // lands the rows, so this one ends quietly.
              if (refusalType === 'superseded') return false
              if (refusalType !== 'changed') throw error
              drain()
              if (buffered.size > 0 || attempt < 4) await new Promise((resolve) => setTimeout(resolve, 100))
            }
          }
          return false
        })
        .finally(() => {
          // A view change from an earlier listing has nothing to release here: `reset` already did.
          if (lifetime !== myLifetime) return
          pendingViews--
          if (pendingViews === 0) drain()
          notifyReadiness()
        })
      queue = Promise.all([queue, run]).then(
        () => {},
        () => {},
      )
      return run
    },
    dispose() {
      disposed = true
      generation++
      workGeneration++
      buffered.clear()
      notifyReadiness()
    },
  }
}

export type PaneRowState = ReturnType<typeof createPaneRowState>
