/**
 * The shared display rules for what a running operation's progress READS like.
 *
 * There is exactly one definition of each number a user sees, and both surfaces
 * that show an operation render it:
 *
 * - **Speed** is the backend's `write-progress.bytesPerSecond` (`EtaEstimator`
 *   in `crates/cmdr-operations/src/eta.rs`), rendered through
 *   the `fileOperations.shared.byteRate` catalog phrasing over a `<Size>`
 *   (the per-second marker is user-facing copy, so it lives in the catalog;
 *   `#lib/units` owns the number). The frontend does NOT compute a second,
 *   instantaneous rate for the active phase. The one frontend-computed rate is
 *   `ScanThroughput`, which covers the SCAN phase only, where the backend emits
 *   no rate at all; its readout is labelled as counting progress, never as
 *   transfer speed.
 * - **ETA** is the backend's `write-progress.etaSeconds`, put through
 *   {@link createEtaSmoother} for display, then `formatDuration`.
 *
 * The smoother is stateful, which is exactly why it lives here rather than
 * being re-implemented per window: the copy dialog smoothed the ETA while the
 * operation queue window rendered it raw, so one operation showed "8m 12s remaining"
 * in one window and "5m 46s" in the other at the same moment.
 *
 * Consumers: `transfer/transfer-progress-state.svelte.ts` (the copy dialog) and
 * `queue/operations-store.svelte.ts` (the operation queue window).
 */

import { bytes, bytesPerSecond, seconds, type ByteCount, type BytesPerSecond, type Seconds } from '#lib/units/index.js'
import type { OpKind, ProgressStep, WriteOperationPhase } from '#lib/ipc/bindings.js'
import type { MessageKey } from '#lib/intl/keys.gen.js'

/** Phases with active work but no honest denominator. Every progress surface
 * uses this one classifier so none falls back to a stale 100% bar. */
export function isIndeterminateProgressPhase(phase: WriteOperationPhase | null): boolean {
  return phase === 'scanning' || phase === 'finishing_compression' || phase === 'finishing_transfer'
}

/** Whether an operation in `phase` is undoing something: taking back what it did, or
 * first checking that the originals are still there (undoing a compress). ❌ Never compare
 * with `rolling_back` alone: a reversal in its check would then read as an ordinary
 * operation, with a Rollback button and a live tree. */
export function isReversalPhase(phase: WriteOperationPhase | null): boolean {
  return phase === 'rolling_back' || phase === 'checking_originals'
}

/** One phase's wording: the plain label, and the one that also says which step
 * it is ("Step 1 of 2: Compressing"). */
const ARCHIVE_PHASE_KEYS: Partial<Record<WriteOperationPhase, { plain: MessageKey; stepped?: MessageKey }>> = {
  // One stage of a copy out of a disk image, never a numbered step of one.
  checking_source: { plain: 'fileOperations.transferProgress.stageCheckingDiskImage' },
  // One stage of a move that takes the rest of a stopped one.
  comparing_both: { plain: 'fileOperations.transferProgress.stageComparingBoth' },
  compressing: {
    plain: 'fileOperations.transferProgress.stageCompressing',
    stepped: 'fileOperations.transferProgress.stageCompressingStep',
  },
  finishing_compression: {
    plain: 'fileOperations.transferProgress.stageFinishingCompression',
    stepped: 'fileOperations.transferProgress.stageFinishingCompressionStep',
  },
  transferring: {
    plain: 'fileOperations.transferProgress.stageTransferringArchive',
    stepped: 'fileOperations.transferProgress.stageTransferringArchiveStep',
  },
  finishing_transfer: {
    plain: 'fileOperations.transferProgress.stageFinishingTransfer',
    stepped: 'fileOperations.transferProgress.stageFinishingTransferStep',
  },
}

/** A message key plus the params it takes. */
export interface PhaseLabel {
  key: MessageKey
  params?: { step: number; total: number }
}

/** Wording for the phases with a label of their own: comparing what a stopped move left in both places, and
 * those that make, move, or check a whole archive: a fresh
 * compress, the check of a disk image before copying out of it, and the upload that ends any edit of a zip on a remote volume (a
 * copy, move, or delete inside one). The phase alone decides, whatever the
 * operation type, and the backend's `step` (set only when a compress zips
 * locally and then uploads) adds "Step n of m". `null` leaves every other phase
 * on the operation-type label. */
export function archivePhaseLabel(
  phase: WriteOperationPhase | null,
  step: ProgressStep | null | undefined,
): PhaseLabel | null {
  const keys = phase === null ? undefined : ARCHIVE_PHASE_KEYS[phase]
  if (keys === undefined) return null
  return step && keys.stepped
    ? { key: keys.stepped, params: { step: step.number, total: step.total } }
    : { key: keys.plain }
}

/**
 * The numbers a `write-progress` event carries, branded.
 *
 * The event's fields all arrive from IPC as bare `number`s sitting next to each
 * other — `bytesDone`, `filesDone`, `bytesPerSecond`, `etaSeconds`. Branding
 * them here, once, at the boundary is what stops an ETA reaching a size
 * formatter or a rate reaching `<Size>`: the mistakes that render a
 * plausible-looking wrong number instead of failing loudly.
 */
export interface TransferReadout {
  bytesDone: ByteCount
  bytesTotal: ByteCount
  /** Backend `EtaEstimator` rate; `null` during its warm-up window. */
  bytesPerSecond: BytesPerSecond | null
  /** Raw backend ETA. Put it through {@link createEtaSmoother} before display. */
  etaSeconds: Seconds | null
}

/** Brand one `write-progress` payload's numbers. Call this at the event edge. */
export function transferReadout(event: {
  bytesDone: number
  bytesTotal: number
  bytesPerSecond?: number | null
  etaSeconds?: number | null
}): TransferReadout {
  return {
    bytesDone: bytes(event.bytesDone),
    bytesTotal: bytes(event.bytesTotal),
    bytesPerSecond: event.bytesPerSecond == null ? null : bytesPerSecond(event.bytesPerSecond),
    etaSeconds: event.etaSeconds == null ? null : seconds(event.etaSeconds),
  }
}

/**
 * The noun the count bar counts, which is not "files" everywhere.
 *
 * A trash moves ITEMS: its denominator is the selection.
 * The start's check of the sources (`preparing`) counts the selection too, and an
 * undo's check of what a compress packed (`checking_originals`) counts files and folders.
 * Both surfaces that render the readout ask this, so neither can label the same
 * phase differently from the other.
 */
export function progressCountKind(kind: OpKind, phase: WriteOperationPhase | null): 'files' | 'items' {
  // A trash and a Change attributes run count items: a top-level item per step, and every file
  // AND folder changed in place.
  if (kind === 'trash' || kind === 'attributes') return 'items'
  if (phase === 'preparing' || phase === 'checking_originals') return 'items'
  return 'files'
}

/** What a bar tops out at while work is left. The Dock and taskbar bar holds the same line (`shell_progress/aggregate.rs`). */
const UNFINISHED_FRACTION_CAP = 0.99

/**
 * Whether every byte and every file counted is done. An axis with no total has nothing to wait for.
 * Never once the work outgrew the scan's count: the backend then raises the totals to what's done,
 * so they match while nobody knows how much is left.
 */
export function isAllWorkDone(work: {
  bytesDone: number
  bytesTotal: number
  filesDone: number
  filesTotal: number
  outgrewTotals?: boolean
}): boolean {
  return !work.outgrewTotals && work.bytesDone >= work.bytesTotal && work.filesDone >= work.filesTotal
}

/**
 * How full a progress bar is, 0–1, and what its percentage rounds from. Full means finished: while
 * work is left it stops at 99%, since one big file landing early can leave 99.8% (or all) of the
 * bytes done with most of the files to come, and a full bar would read as finished or stuck.
 */
export function shownFraction({ done, total, allDone }: { done: number; total: number; allDone: boolean }): number {
  if (total <= 0) return 0
  return Math.min(allDone ? 1 : UNFINISHED_FRACTION_CAP, Math.max(0, done / total))
}

/**
 * Share of the gap to the latest backend value that the display ETA closes per
 * tick. Real changes still propagate fast (progress ticks land every ~200 ms,
 * so four ticks is under a second), while single-tick jitter is damped.
 */
export const ETA_SMOOTHING_FACTOR = 0.25

export interface EtaSmoother {
  /** Feed the latest raw backend ETA; returns the value to display. `null` clears. */
  push: (rawSeconds: Seconds | null) => Seconds | null
  /** The current display value, without feeding a new sample. */
  readonly value: Seconds | null
  /** Drop the history, so the next sample is adopted as-is. */
  reset: () => void
}

/**
 * Smooth a backend ETA for display. Display-only: the backend estimator stays
 * unsmoothed and reacts to real changes immediately.
 *
 * A `null` sample clears the state, which is what a phase transition wants —
 * the backend estimator resets there, so the displayed number should re-warm
 * with it instead of dragging the previous phase's value along.
 */
export function createEtaSmoother(): EtaSmoother {
  let current: Seconds | null = null

  return {
    push(rawSeconds: Seconds | null): Seconds | null {
      if (rawSeconds === null) {
        current = null
      } else if (current === null) {
        current = rawSeconds
      } else {
        current = seconds(current + ETA_SMOOTHING_FACTOR * (rawSeconds - current))
      }
      return current
    },
    get value(): Seconds | null {
      return current
    },
    reset(): void {
      current = null
    },
  }
}
