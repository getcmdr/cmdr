/**
 * The failures the corner is done with: once a newer job ends well, "Couldn't finish" from before it
 * doesn't come back, since right after a good copy it reads as if THAT copy had stopped. The failure
 * itself stays in the operation queue until someone dismisses it there.
 *
 * "Newer" is by when each job first showed up in the queue. A failure of a job that started AFTER
 * the one that ended well stays: live work held the corner, so nobody has seen it there yet.
 *
 * A finished job leaves the snapshot the way a canceled one does, so the good ending comes from
 * `write-complete`.
 */

import { getMainWindowOperationRows } from '#lib/file-operations/queue/main-window-operations.svelte.js'
import { isInstantOperation, type OperationRow } from '#lib/file-operations/queue/operations-store.svelte.js'
import type { WriteCompleteEvent } from '#lib/ipc/bindings.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { onWriteComplete } from '#lib/tauri-commands/index.js'
import { isFollowedElsewhere } from './operation-chip'

const log = getAppLogger('queue')

let older = $state.raw<ReadonlySet<string>>(new Set())

/** When each job in the queue first showed up, as a running number. Nothing renders from it. */
// eslint-disable-next-line svelte/prefer-svelte-reactivity -- bookkeeping only; reactivity would re-run the effect that writes it
const arrivals = new Map<string, number>()
let nextArrival = 0

/** The failed operations the corner no longer speaks of. Reactive. */
export function getOlderFailures(): ReadonlySet<string> {
  return older
}

/** Notes who's new in the queue, and forgets who left it (an operation id is never reused). */
export function noteOperations(rows: OperationRow[]): void {
  // eslint-disable-next-line svelte/prefer-svelte-reactivity -- transient local, not reactive state
  const present = new Set(rows.map((row) => row.snapshot.operationId))
  for (const id of arrivals.keys()) if (!present.has(id)) arrivals.delete(id)
  for (const id of present) if (!arrivals.has(id)) arrivals.set(id, nextArrival++)
  if ([...older].every((id) => present.has(id))) return
  // eslint-disable-next-line svelte/prefer-svelte-reactivity -- replaced whole, never mutated
  older = new Set([...older].filter((id) => present.has(id)))
}

function noteGoodEnding({ operationId, operationType }: WriteCompleteEvent): void {
  const rows = getMainWindowOperationRows()
  noteOperations(rows)
  // What the corner never shows can't be mistaken for the failure either.
  const ended = rows.find((row) => row.snapshot.operationId === operationId)
  if (isInstantOperation(operationType)) return
  if (ended ? isFollowedElsewhere(ended.snapshot) : operationType === 'edit') return
  // Too quick to have been listed: nothing in the queue is newer.
  const arrival = arrivals.get(operationId) ?? nextArrival
  const overtaken = rows
    .filter(({ snapshot }) => snapshot.status === 'failed' && (arrivals.get(snapshot.operationId) ?? 0) < arrival)
    .map(({ snapshot }) => snapshot.operationId)
  if (overtaken.length > 0) older = new Set([...older, ...overtaken])
}

let stop: (() => void) | null = null

/** Starts watching. Idempotent, and never throws; pair with {@link stopOlderFailuresWatch}. */
export async function startOlderFailuresWatch(): Promise<void> {
  if (stop) return
  const watch = { stopped: false }
  let unlisten: (() => void) | null = null
  const stopEffect = $effect.root(() => {
    $effect(() => {
      noteOperations(getMainWindowOperationRows())
    })
  })
  stop = () => {
    watch.stopped = true
    stopEffect()
    unlisten?.()
  }
  try {
    const off = await onWriteComplete(noteGoodEnding)
    if (watch.stopped) off()
    else unlisten = off
  } catch (error) {
    log.warn('Could not watch finished operations for the status corner: {error}', { error })
  }
}

export function stopOlderFailuresWatch(): void {
  stop?.()
  stop = null
  arrivals.clear()
  // eslint-disable-next-line svelte/prefer-svelte-reactivity -- replaced whole, never mutated
  older = new Set()
}
