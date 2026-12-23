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
  /** Whether the write is still wanted, asked in that same turn. Omitted: it always is. */
  isWanted?: () => boolean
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
  if (!rowState.matches(token) || write.isWanted?.() === false) return false
  write.apply(value)
  return true
}

/**
 * - `applied`: the write ran, on the rows it was read from.
 * - `keptChanging`: the rows never held still within the budget. Nothing was written.
 * - `otherListing`: the pane shows another listing now. Nothing was written: a name never
 *   chases a same-named file into another folder.
 * - `calledOff`: `isWanted` said no. Nothing was written.
 */
export type RowWriteOutcome = 'applied' | 'keptChanging' | 'otherListing' | 'calledOff'

/** How long the rows get to hold still, from now. */
export function rowSettleDeadline(): number {
  return Date.now() + ROW_SETTLE_BUDGET_MS
}

/**
 * `applyToCurrentRows`, looking up again until the rows hold still or `deadline` passes, after
 * which nothing is written, a lookup still out included. The second try follows at once (a landing
 * folder's own view change often fails the first), the rest every `PRESS_RETRY_MS`. A re-sort or
 * filter in flight counts as moving: it lands with the selection and cursor it was sent, which
 * would undo this write.
 */
export async function applyOnceRowsHold<T>(
  rowState: Pick<PaneRowState, 'capture' | 'matches' | 'unsettledBy' | 'whenReady'>,
  write: RowWrite<T>,
  deadline: number = rowSettleDeadline(),
): Promise<RowWriteOutcome> {
  const { listingId } = rowState.capture()
  const isWanted = () => write.isWanted?.() ?? true
  /** Why no try can succeed any more, or `null` while one still can. */
  const ended = (): RowWriteOutcome | null => {
    if (rowState.capture().listingId !== listingId || rowState.unsettledBy().includes('disposed')) return 'otherListing'
    return isWanted() ? null : 'calledOff'
  }
  const inTime = { ...write, isWanted: () => Date.now() <= deadline && isWanted() }
  for (let tries = 1; ; tries++) {
    if (!(await viewChangeLanded(rowState, deadline))) return ended() ?? 'keptChanging'
    try {
      if (await applyToCurrentRows(rowState, inTime)) return 'applied'
    } catch (error) {
      // The backend drops a listing the pane walks away from, so that refusal is no news.
      const why = ended()
      if (why) return why
      throw error
    }
    const wait = tries === 1 ? 0 : PRESS_RETRY_MS
    if (ended() === null && Date.now() + wait > deadline) return 'keptChanging'
    if (ended() === null && wait > 0) await new Promise((resolve) => setTimeout(resolve, wait))
    const why = ended()
    if (why) return why
  }
}

/**
 * Waits for a re-sort, filter, or hidden-files switch in flight, which lands with the selection and
 * cursor it was sent: whatever is written before then is undone. `false`: still out at `deadline`,
 * or the pane is gone.
 */
export async function viewChangeLanded(
  rowState: Pick<PaneRowState, 'unsettledBy' | 'whenReady'>,
  deadline: number,
): Promise<boolean> {
  for (;;) {
    const holding = rowState.unsettledBy()
    if (holding.includes('disposed')) return false
    if (!holding.includes('viewChange')) return true
    const left = deadline - Date.now()
    if (left <= 0) return false
    // Other things can hold the rows past the view change, so ready is no more than an early wake-up.
    await rowState.whenReady(Math.min(PRESS_RETRY_MS, left))
  }
}
