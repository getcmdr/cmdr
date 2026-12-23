import { findFileIndices } from '#lib/tauri-commands/index.js'
import type { PaneRowState } from './pane-row-state'
import { applyToCurrentRows } from './settled-rows'

/**
 * How long finished sources gather before ONE lookup finds their rows and ONE write
 * deselects them. An operation over 200k files reports each source on its own; a lookup
 * per source was 400k IPC calls, and a reactive write per source re-walks every visible
 * row each time. A frame's worth per batch is invisible. While a lookup is out, the next
 * batch keeps gathering, so a slow round trip grows the batches instead of the queue.
 */
export const GRADUAL_DESELECT_BATCH_MS = 16

/**
 * How many lookups a finished source gets when the rows keep moving under them (a diff
 * landed mid-lookup). Past that it stays selected, the same as a row whose lookup missed.
 */
export const GRADUAL_DESELECT_TRIES = 3

export interface DeselectBatcherDeps {
  rowState: Pick<PaneRowState, 'capture' | 'matches' | 'beginAsyncWork'>
  /** The operation snapshot the queued names belong to; a different one drops them. */
  getOperationSelectedNames: () => string[] | 'all' | null
  getHasParent: () => boolean
  /** Deselects frontend row indices in one write. */
  removeIndices: (indices: number[]) => void
}

interface Queued {
  name: string
  tries: number
  /** The rows the source finished under: a name never chases a same-named file into another folder. */
  listingId: string
  generation: number
}

/**
 * Turns finished sources (by filename) into deselected rows, a batch at a time: per batch,
 * ONE `findFileIndices` checked against the pane's rows (`settled-rows.ts`), then ONE
 * `removeIndices` write. At most one lookup is out at once.
 *
 * Rows found under a revision that has moved since (a diff landed mid-lookup) name other
 * files now, so those names go round again (`GRADUAL_DESELECT_TRIES`). The pipeline holds
 * one `beginAsyncWork` while anything is queued or out, so row readiness waits for it.
 */
export function createDeselectBatcher(deps: DeselectBatcherDeps) {
  let queued: Queued[] = []
  let timer: ReturnType<typeof setTimeout> | null = null
  let inFlight = false
  let endWork: (() => void) | null = null
  let disposed = false

  function settleIfIdle(): void {
    if (inFlight || timer !== null || queued.length > 0) return
    endWork?.()
    endWork = null
  }

  function schedule(): void {
    if (disposed || inFlight || timer !== null || queued.length === 0) return
    timer = setTimeout(() => {
      timer = null
      void resolveBatch()
    }, GRADUAL_DESELECT_BATCH_MS)
  }

  async function resolveBatch(): Promise<void> {
    const token = deps.rowState.capture()
    // A source finished in rows the pane has since left (another folder, a reload) is moot.
    const batch = queued.filter((item) => item.listingId === token.listingId && item.generation === token.generation)
    queued = []
    const snapshot = deps.getOperationSelectedNames()
    if (batch.length === 0 || snapshot === null) {
      settleIfIdle()
      return
    }
    inFlight = true
    let again: Queued[] = []
    try {
      let hits = batch
      const applied = await applyToCurrentRows(deps.rowState, {
        read: async () => {
          const found = await findFileIndices(
            token.listingId,
            batch.map((item) => item.name),
            token.includeHidden,
          )
          hits = batch.filter((item) => Object.hasOwn(found, item.name))
          return found
        },
        apply: (found) => {
          if (disposed || deps.getOperationSelectedNames() !== snapshot) return
          const offset = deps.getHasParent() ? 1 : 0
          const indices = hits.map((item) => found[item.name] + offset)
          if (indices.length > 0) deps.removeIndices(indices)
        },
      })
      if (!applied && !disposed && deps.getOperationSelectedNames() === snapshot) again = hits
    } catch {
      // The listing is gone or unreadable: nothing left to deselect in it.
    } finally {
      inFlight = false
      for (const item of again)
        if (item.tries + 1 < GRADUAL_DESELECT_TRIES) queued.push({ ...item, tries: item.tries + 1 })
      schedule()
      settleIfIdle()
    }
  }

  return {
    /** A source of this pane's operation finished; its row leaves with the next batch. */
    queue(name: string): void {
      if (disposed) return
      const { listingId, generation } = deps.rowState.capture()
      queued.push({ name, tries: 0, listingId, generation })
      endWork ??= deps.rowState.beginAsyncWork()
      schedule()
    },
    dispose(): void {
      disposed = true
      if (timer !== null) clearTimeout(timer)
      timer = null
      queued = []
      inFlight = false
      settleIfIdle()
    },
  }
}
