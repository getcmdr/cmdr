/**
 * Turns names into row numbers and writes them to the pane, only while those numbers
 * still name the same files.
 *
 * The backend answers a name with a row number in ITS rows, and the pane applies each
 * change a moment later. A file added or removed in between shifts every row below it,
 * so an unchecked number selects the neighbor (#2260: an agent asked for `list.txt` and
 * got `plan.txt`). So: note the revision the pane applied, look up, have the backend
 * confirm it's still at that revision, and check the pane is too.
 *
 * Reading the rows a press already holds is the other direction: `pressed-rows.ts`.
 */
import { getSelectionSnapshot } from '#lib/tauri-commands/index.js'
import type { PaneRowState, RowStateToken } from './pane-row-state'
import { PRESS_RETRY_MS, ROW_SETTLE_BUDGET_MS } from './pressed-rows'

export interface RowWrite<T> {
  /** Reads row numbers from the backend, in `token`'s listing and visibility. */
  read: (token: RowStateToken) => Promise<T>
  /**
   * Writes them to the pane. Runs in the same turn as the last check, so no diff lands in
   * between. ❗ Read the pane's own selection or cursor HERE, never before the lookup.
   */
  apply: (value: T) => void
}

/**
 * One try. `false` when the rows moved meanwhile: `apply` didn't run. A `read` that throws
 * goes to the caller.
 */
export async function applyToCurrentRows<T>(
  rowState: Pick<PaneRowState, 'capture' | 'matches'>,
  write: RowWrite<T>,
): Promise<boolean> {
  const token = rowState.capture()
  const value = await write.read(token)
  try {
    // Answers only if the backend rows are still the ones `value` was read from.
    await getSelectionSnapshot(token.listingId, token.includeHidden, [], token.sequence)
  } catch {
    return false
  }
  if (!rowState.matches(token)) return false
  write.apply(value)
  return true
}

/**
 * - `applied`: the write ran, on the rows it was read from.
 * - `keptChanging`: the rows never held still within the budget. Nothing was written.
 * - `otherListing`: the pane shows another listing now. Nothing was written: a name never
 *   chases a same-named file into another folder.
 */
export type RowWriteOutcome = 'applied' | 'keptChanging' | 'otherListing'

/**
 * `applyToCurrentRows`, looking up again every `PRESS_RETRY_MS` until the rows hold still or
 * `budgetMs` runs out. A re-sort or filter in flight counts as moving: it lands with the
 * selection and cursor it was sent, which would undo this write.
 */
export async function applyOnceRowsHold<T>(
  rowState: Pick<PaneRowState, 'capture' | 'matches' | 'unsettledBy'>,
  write: RowWrite<T>,
  budgetMs: number = ROW_SETTLE_BUDGET_MS,
): Promise<RowWriteOutcome> {
  const deadline = Date.now() + budgetMs
  const { listingId } = rowState.capture()
  const stillShown = () => rowState.capture().listingId === listingId
  for (;;) {
    if (!rowState.unsettledBy().includes('viewChange')) {
      try {
        if (await applyToCurrentRows(rowState, write)) return 'applied'
      } catch (error) {
        // The backend drops a listing the pane walks away from, so that refusal is no news.
        if (!stillShown()) return 'otherListing'
        throw error
      }
    }
    if (!stillShown()) return 'otherListing'
    if (Date.now() + PRESS_RETRY_MS > deadline) return 'keptChanging'
    await new Promise((resolve) => setTimeout(resolve, PRESS_RETRY_MS))
    if (!stillShown()) return 'otherListing'
  }
}
