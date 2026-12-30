/**
 * Reactive state + open/close seam for the alpha "Operation log" dialog.
 *
 * Menu-triggered (View > Operation log, ⌥⌘L) and command-palette-reachable, modeled
 * on the What's-new trigger: `$state` lives here because reactive state needs a
 * `.svelte.ts` file, and `+page.svelte` mounts `OperationLogDialog` against
 * `operationLogState.open`. The dialog reads the newest 50 operations on open and
 * appends 50 more on demand (requirement 6b). The paging offset is `entries.length`
 * (one source of truth), so an append can't desync from what's shown.
 *
 * While it's open, `operations-changed` keeps the listed rows true: `catchUp`.
 */

import {
  getOperationLogDetail,
  getRecentOperationLogEntries,
  onOperationsChanged,
  trackEvent,
  type OperationRow,
  type OperationSnapshot,
} from '#lib/tauri-commands/index.js'
import { isTerminalStatus } from '#lib/file-operations/queue/operations-store.svelte.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { createCoalesced } from '#lib/utils/timing.js'
import { rowRollbackAction } from './operation-log-labels'

const log = getAppLogger('operationLog')

/** One page: the newest 50 on open, then 50 more per "Load more". */
export const OPERATION_LOG_PAGE = 50

/** How many operations opening at `newestRollbackable` looks through before it settles for the top. */
export const ROLLBACK_LOOK_BACK = 1000

/** Which operation the list opens on: the newest one, or the newest that can still be rolled back. */
export type OperationLogStart = 'top' | 'newestRollbackable'

interface OperationLogState {
  open: boolean
  /** The operation the cursor starts on, or `null` for the newest. */
  startOpId: string | null
  entries: OperationRow[]
  /** `true` while the first page is loading (the dialog shows a spinner). */
  loading: boolean
  /** `true` when the first-page read threw (the dialog shows a friendly notice). */
  loadError: boolean
  /** `true` when the last page came back full, so more operations may exist. */
  hasMore: boolean
  /** `true` while a "Load more" append is in flight (disables the button). */
  loadingMore: boolean
}

export const operationLogState = $state<OperationLogState>({
  open: false,
  startOpId: null,
  entries: [],
  loading: false,
  loadError: false,
  hasMore: false,
  loadingMore: false,
})

/** The operations the queue last said it holds, or `null` when it hasn't spoken since the dialog opened. */
let live: OperationSnapshot[] | null = null
/** The reversals that already had their operation looked up, by id. */
let knownReversals: string[] = []
let stopFollowing: (() => void) | null = null

/** Follows the queue until {@link closeOperationLog}. Resolves once events can't be missed. */
async function followOperations(): Promise<void> {
  live = null
  knownReversals = []
  try {
    const stop = await onOperationsChanged((event) => {
      if (!operationLogState.open) return
      // A retained failure stays listed, but it has ended like any other.
      live = event.operations.filter((op) => !isTerminalStatus(op.status))
      void catchUp.call(null)
    })
    stopFollowing?.()
    stopFollowing = stop
    // Closed while subscribing.
    if (!operationLogState.open) stopFollowingOperations()
  } catch (e) {
    // The rows stay as they were read, as they'd be on a static page.
    log.warn("Couldn't follow running operations: {error}", { error: e })
  }
}

function stopFollowingOperations(): void {
  stopFollowing?.()
  stopFollowing = null
}

export function closeOperationLog(): void {
  operationLogState.open = false
  stopFollowingOperations()
}

/**
 * The operation a row waits on, or `null` when it waits on none: itself while it's queued or
 * running, its reversal while it's rolling back (`undefined` when the journal doesn't name it
 * yet, because the reversal still waits in the queue).
 */
function waitsOn(entry: OperationRow): { opId: string | undefined } | null {
  if (entry.executionStatus === 'queued' || entry.executionStatus === 'running') return { opId: entry.opId }
  if (entry.rollbackState === 'rollingBack') return { opId: entry.inverseOpId ?? undefined }
  return null
}

/**
 * Bring the listed rows up to what the queue last said, from the journal:
 * - A row that waits on an operation the queue no longer holds is read again. The backend
 *   journals an ending before the queue lets go, so one read finds it.
 * - A reversal nobody here started (an agent's, the queue's) names no operation, so its first
 *   sight reads the listed rows once more, which finds the one that's rolling back.
 *
 * One pass at a time, the newest request kept, so an older answer can't land over a newer one.
 */
const catchUp = createCoalesced<null>(async () => {
  if (live === null || !operationLogState.open) return
  const liveIds = new Set(live.map((op) => op.operationId))
  const named = new Set(operationLogState.entries.map((entry) => entry.inverseOpId))
  const reversals = live.filter((op) => op.reverses !== null).map((op) => op.operationId)
  if (reversals.some((id) => !named.has(id) && !knownReversals.includes(id))) await rereadListed()
  // Only the live ones: an id that left the queue never comes back.
  knownReversals = reversals
  const ended = operationLogState.entries.filter((entry) => {
    const waited = waitsOn(entry)
    return waited !== null && (waited.opId === undefined || !liveIds.has(waited.opId))
  })
  await Promise.all(ended.map((entry) => refreshOperation(entry.opId)))
})

/**
 * What a fresh read makes of a listed row: the journal's word, except for which reversal is
 * rolling it back. The journal names one only once it runs, so while it waits in the queue a
 * read finds none, or an earlier try's, and the row would lose the Pause and Cancel of the
 * undo just asked for. So the one the row names stays until the read names one that's live.
 */
function adopt(entry: OperationRow, fresh: OperationRow): OperationRow {
  if (entry.rollbackState !== 'rollingBack' || fresh.rollbackState !== 'rollingBack') return fresh
  const namesALiveOne = live?.some((op) => op.operationId === fresh.inverseOpId) === true
  return namesALiveOne ? fresh : { ...fresh, inverseOpId: entry.inverseOpId ?? fresh.inverseOpId }
}

/** Read the listed rows again, leaving the list itself (its length and order) as it is. */
async function rereadListed(): Promise<void> {
  try {
    // One page more than what's listed: operations that started meanwhile push these down.
    const limit = operationLogState.entries.length + OPERATION_LOG_PAGE
    const fresh = await getRecentOperationLogEntries(limit, 0)
    const freshById = new Map(fresh.map((row) => [row.opId, row]))
    operationLogState.entries = operationLogState.entries.map((entry) => {
      const read = freshById.get(entry.opId)
      return read === undefined ? entry : adopt(entry, read)
    })
  } catch (e) {
    log.warn("Couldn't re-read the listed operations: {error}", { error: e })
  }
}

/** The newest of `rows` the dialog offers a rollback for, or `-1`. */
function newestRollbackable(rows: OperationRow[]): number {
  return rows.findIndex((row) => rowRollbackAction(row) !== null)
}

/**
 * The rows to open on, given the first page: that page, unless the newest operation that can
 * still be rolled back sits further down. Then everything down to it, so the rows above stay
 * listed. One more read at most, however long the log is.
 */
async function readFromNewestRollbackable(
  firstPage: OperationRow[],
): Promise<Pick<OperationLogState, 'entries' | 'hasMore' | 'startOpId'>> {
  const hasMore = firstPage.length === OPERATION_LOG_PAGE
  const top = { entries: firstPage, hasMore, startOpId: null }
  const at = newestRollbackable(firstPage)
  if (at !== -1) return { ...top, startOpId: firstPage[at].opId }
  if (!hasMore) return top
  try {
    const limit = ROLLBACK_LOOK_BACK - OPERATION_LOG_PAGE
    const further = await getRecentOperationLogEntries(limit, OPERATION_LOG_PAGE)
    const furtherAt = newestRollbackable(further)
    if (furtherAt === -1) return top
    const listed = firstPage.map((row) => row.opId)
    const down = further.slice(0, furtherAt + 1).filter((row) => !listed.includes(row.opId))
    return {
      entries: [...firstPage, ...down],
      hasMore: further.length > furtherAt + 1 || further.length === limit,
      startOpId: further[furtherAt].opId,
    }
  } catch (e) {
    // The first page stands; the log is there to pick from.
    log.warn("Couldn't look further for an operation to roll back: {error}", { error: e })
    return top
  }
}

/**
 * Opens the dialog and loads the newest page. Idempotent: a menu/palette/shortcut
 * double-fire opens it once. Always opens (even on a read failure) so the menu
 * item never feels dead; the failure surfaces as a friendly in-dialog notice.
 * `startAt` is where the cursor starts, or `startOpId` for one operation of the newest page; it never
 * moves on its own after that.
 */
export async function openOperationLog({
  startAt = 'top',
  startOpId = null,
}: { startAt?: OperationLogStart; startOpId?: string | null } = {}): Promise<void> {
  if (operationLogState.open) return

  // No `trigger` prop: the menu item, ⌥⌘L, and the palette all arrive as the one
  // `log.operationLog` command. Past the guard, so a double-fire counts once.
  void trackEvent('operation_log_opened')
  operationLogState.open = true
  operationLogState.loading = true
  operationLogState.loadError = false
  operationLogState.entries = []
  operationLogState.startOpId = null
  operationLogState.hasMore = false

  // Before the read, so an operation that ends between the two isn't missed.
  await followOperations()
  try {
    const page = await getRecentOperationLogEntries(OPERATION_LOG_PAGE, 0)
    const opening =
      startAt === 'newestRollbackable'
        ? await readFromNewestRollbackable(page)
        : { entries: page, hasMore: page.length === OPERATION_LOG_PAGE, startOpId }
    Object.assign(operationLogState, opening)
  } catch (e) {
    operationLogState.loadError = true
    log.warn("Couldn't load the operation log: {error}", { error: e })
  } finally {
    operationLogState.loading = false
  }
  await catchUp.call(null)
}

/**
 * Appends the next page. Offset is the current entry count, so pages overlap only when
 * operations started since the open pushed the listed ones down; those repeats are left
 * out. A short read means no more operations exist.
 */
export async function loadMoreOperations(): Promise<void> {
  if (operationLogState.loadingMore || !operationLogState.hasMore) return

  operationLogState.loadingMore = true
  try {
    const page = await getRecentOperationLogEntries(OPERATION_LOG_PAGE, operationLogState.entries.length)
    const listed = operationLogState.entries.map((entry) => entry.opId)
    operationLogState.entries = [...operationLogState.entries, ...page.filter((row) => !listed.includes(row.opId))]
    operationLogState.hasMore = page.length === OPERATION_LOG_PAGE
  } catch (e) {
    // A failed append leaves what's already shown intact and keeps `hasMore`, so Load
    // more stays up as the retry. Hiding it would make the list read as the whole history.
    log.warn("Couldn't load more operations: {error}", { error: e })
  } finally {
    operationLogState.loadingMore = false
  }
  await catchUp.call(null)
}

/**
 * Flip a row to "rolling back" once its dispatch has landed, and record which
 * operation is doing the rolling.
 *
 * Not a guess: the backend's gate records `rolling_back` in the journal
 * synchronously, before the dispatch returns, so this only repeats what the journal
 * already says. It's also the whole of the user's feedback that the press landed,
 * since the reversal belongs to the operation queue from that moment on: the row's
 * badge changes under their cursor, and the status corner picks the operation up.
 *
 * `inverseOpId` is the same field a fresh read fills (`OperationRow.inverse_op_id`),
 * carrying the same journal fact, so the row's Pause and Cancel work whether the
 * dialog started this reversal or found it already running. ❌ Not a second source
 * of truth: a dispatch and a re-read can't disagree about which operation the
 * backend just opened.
 */
export function markOperationRollingBack(opId: string, inverseOpId: string): void {
  operationLogState.entries = operationLogState.entries.map((entry) =>
    entry.opId === opId ? { ...entry, rollbackState: 'rollingBack', nothingRolledBack: false, inverseOpId } : entry,
  )
  // A quick reversal can be over before its dispatch answers, and nothing says so twice.
  void catchUp.call(null)
}

/**
 * Re-read ONE row's header from the journal and swap it in place. A row the journal no
 * longer has is left alone.
 */
export async function refreshOperation(opId: string): Promise<void> {
  try {
    // Zero items: only the header drifts; a finished operation's items don't.
    const detail = await getOperationLogDetail(opId, 0, 0)
    if (detail === null) return
    operationLogState.entries = operationLogState.entries.map((entry) =>
      entry.opId === opId ? adopt(entry, detail.operation) : entry,
    )
  } catch (e) {
    // The row keeps what it showed; reopening the dialog reads it fresh.
    log.warn("Couldn't refresh operation {opId}: {error}", { opId, error: e })
  }
}
