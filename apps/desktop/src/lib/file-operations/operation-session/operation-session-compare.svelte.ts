/**
 * Comparing a clash's two files, as the session holds it (#778): where the
 * comparison of the clash the operation is parked on stands, and the two
 * commands that start and stop it.
 *
 * It lives on the session for the reason the answer does: the progress dialog
 * and the main window's prompt are two views of one clash, an agent over MCP can
 * start a comparison neither of them asked for, and the events arrive through
 * the window's fan-out like every other word about the operation. So the state
 * is one value per operation, fed by `write-conflict-compare-progress` and
 * `write-conflict-compared`, and seeded from `pending_write_conflict_compare`
 * for a view that arrives after the events went by.
 *
 * ## One clash at a time, named
 *
 * The held status always NAMES its clash (`conflictId`), and a view renders it
 * only for the clash it is showing. An operation raises its clashes one at a
 * time with rising ids, so a word about an OLDER clash than the one held is
 * stale and dropped: a late event for the last clash must never paint the next.
 *
 * ## A verdict is final, a cancel isn't
 *
 * `same`, `differs`, and `unreadable` settle the question for that clash, so a
 * late tick or a stale seed for it can't take the verdict back. `cancelled`
 * means only that it stopped; the person may ask again, and the new run's
 * ticks replace it.
 *
 * Nothing here throws, like every session command: a start that never landed
 * answers `null`, and a refusal answers the typed reason.
 */

import {
  cancelWriteConflictCompare,
  compareWriteConflict,
  pendingWriteConflictCompare,
  type CompareRefusal,
  type ConflictCompareStatus,
  type ConflictId,
  type WriteConflictCompareProgressEvent,
  type WriteConflictComparedEvent,
} from '#lib/tauri-commands/index.js'
import { getAppLogger } from '#lib/logging/logger.js'

const log = getAppLogger('operationSession')

/** How a request to compare went: it started, the backend refused it (typed), or it never landed (`null`). */
export type CompareRequestOutcome = 'started' | CompareRefusal | null

export interface ConflictCompareCommands {
  /** Where comparing the files of the operation's latest compared clash stands,
   *  or `null` when none was compared. Names its clash: a view shows it only for
   *  the clash on its screen. */
  readonly conflictCompare: ConflictCompareStatus | null
  /** Starts comparing the files of the clash `conflictId` names. `already_running`
   *  re-reads where it stands, so a second view shows the run the first one began. */
  compareConflict: (conflictId: ConflictId) => Promise<CompareRequestOutcome>
  /** Stops a running comparison; its `cancelled` verdict follows on the event.
   *  `true` when one was running. */
  cancelConflictCompare: (conflictId: ConflictId) => Promise<boolean>
  /** Reads where the pending clash's comparison stands, for a view that arrived
   *  after its events (an agent started it, or the prompt opened late). */
  syncConflictCompare: () => Promise<void>
}

export interface ConflictCompareState extends ConflictCompareCommands {
  applyProgress: (event: WriteConflictCompareProgressEvent) => void
  applyCompared: (event: WriteConflictComparedEvent) => void
}

/** A verdict that settles its clash: anything but a stop. */
function isFinal(status: ConflictCompareStatus): boolean {
  return status.verdict !== null && status.verdict.type !== 'cancelled'
}

/**
 * ❌ Never call this directly: the session composes it, so every view of the
 * operation reads the one comparison.
 */
export function createConflictCompareState(operationId: string): ConflictCompareState {
  let status = $state.raw<ConflictCompareStatus | null>(null)

  /** Takes `next` unless it's about an older clash, or would reopen a settled one. */
  function adopt(next: ConflictCompareStatus): void {
    const held = status
    if (held !== null) {
      if (next.conflictId < held.conflictId) return
      if (next.conflictId === held.conflictId && isFinal(held) && next.verdict === null) return
    }
    status = next
  }

  async function syncConflictCompare(): Promise<void> {
    try {
      const pending = await pendingWriteConflictCompare(operationId)
      if (pending !== null) adopt(pending)
    } catch (error) {
      log.warn('Couldn’t read the clash comparison on op={operationId}: {error}', { operationId, error })
    }
  }

  return {
    get conflictCompare(): ConflictCompareStatus | null {
      return status
    },

    applyProgress(event: WriteConflictCompareProgressEvent): void {
      adopt({
        conflictId: event.conflictId,
        bytesCompared: event.bytesCompared,
        totalBytes: event.totalBytes,
        verdict: null,
      })
    },

    applyCompared(event: WriteConflictComparedEvent): void {
      const held = status?.conflictId === event.conflictId ? status : null
      adopt({
        conflictId: event.conflictId,
        bytesCompared: held?.bytesCompared ?? 0,
        totalBytes: held?.totalBytes ?? null,
        verdict: event.verdict,
      })
    },

    async compareConflict(conflictId: ConflictId): Promise<CompareRequestOutcome> {
      let answer: Awaited<ReturnType<typeof compareWriteConflict>>
      try {
        answer = await compareWriteConflict(operationId, conflictId)
      } catch (error) {
        log.error('Couldn’t start comparing the clash on op={operationId}: {error}', { operationId, error })
        return null
      }
      if (answer.status === 'error') {
        log.info('Comparing the clash on op={operationId} didn’t start ({refusal})', {
          operationId,
          refusal: answer.error,
        })
        // Somebody else's run is on: show it rather than nothing.
        if (answer.error === 'already_running') await syncConflictCompare()
        return answer.error
      }
      // The events may have overtaken this reply (a small file is compared in
      // one tick), so the run only starts from zero when nothing newer is held.
      const held = status
      const heardThisRun = held?.conflictId === conflictId && held.verdict?.type !== 'cancelled'
      if (!heardThisRun) adopt({ conflictId, bytesCompared: 0, totalBytes: answer.data.totalBytes, verdict: null })
      return 'started'
    },

    async cancelConflictCompare(conflictId: ConflictId): Promise<boolean> {
      try {
        const stopped = await cancelWriteConflictCompare(operationId, conflictId)
        // Nothing was running, yet something may still read as running here:
        // its verdict was missed. Ask where it stands instead of guessing.
        if (!stopped) await syncConflictCompare()
        return stopped
      } catch (error) {
        log.error('Couldn’t stop comparing the clash on op={operationId}: {error}', { operationId, error })
        return false
      }
    },

    syncConflictCompare,
  }
}
