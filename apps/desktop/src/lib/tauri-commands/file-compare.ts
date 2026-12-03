// Compare window commands (open, lines, segments, view, bytes, find change, close)

import type { UnlistenFn } from '@tauri-apps/api/event'
import type { Window } from '@tauri-apps/api/window'

import {
  commands,
  events,
  type ByteVerdict,
  type CompareAxis,
  type CompareChangeTarget,
  type CompareError,
  type CompareFileInfo,
  type CompareFold,
  type CompareKind,
  type CompareLayout,
  type CompareLine,
  type CompareLinesChunk,
  type CompareMode,
  type CompareOpenResult,
  type CompareProgress,
  type CompareSegment,
  type CompareSegmentKind,
  type CompareSegmentsChunk,
  type CompareSide,
  type CompareView,
  type InlineRange,
  type LineEnding,
  type RowRange,
} from '#lib/ipc/bindings.js'

export type {
  ByteVerdict,
  CompareAxis,
  CompareChangeTarget,
  CompareError,
  CompareFileInfo,
  CompareFold,
  CompareKind,
  CompareLayout,
  CompareLine,
  CompareLinesChunk,
  CompareMode,
  CompareOpenResult,
  CompareProgress,
  CompareSegment,
  CompareSegmentKind,
  CompareSegmentsChunk,
  CompareSide,
  CompareView,
  InlineRange,
  LineEnding,
  RowRange,
}

/**
 * Throws a compare refusal as an `Error` carrying the typed `compareError`. Callers
 * branch on `asCompareError(e)?.kind`; the message is a log diagnostic only, ❌ never
 * what a person reads.
 */
function throwCompareError(error: CompareError): never {
  throw Object.assign(new Error(error.kind), { compareError: error })
}

/** The typed compare refusal behind a caught value, or `null` when it isn't one. */
export function asCompareError(error: unknown): CompareError | null {
  if (typeof error !== 'object' || error === null) return null
  const carried = (error as { compareError?: unknown }).compareError
  return typeof carried === 'object' && carried !== null && 'kind' in carried ? (carried as CompareError) : null
}

/**
 * Listens for `compare-open-progress` on ONE compare window: how far its open has got.
 * Scoped to `window` because the backend emits to the window's label.
 */
export function onCompareOpenProgress(
  window: Window,
  handler: (progress: CompareProgress) => void,
): Promise<UnlistenFn> {
  return events.compareOpenProgress(window).listen((event) => {
    handler(event.payload)
  })
}

/** Where one side of a compare comes from. */
export interface CompareInput {
  path: string
  volumeId: string
}

/** Opens both files for the compare window `windowLabel` and compares them. */
export async function compareOpen(
  windowLabel: string,
  left: CompareInput,
  right: CompareInput,
  mode: CompareMode,
  view: CompareView,
): Promise<CompareOpenResult> {
  const res = await commands.compareOpen(windowLabel, left.path, left.volumeId, right.path, right.volumeId, mode, view)
  if (res.status === 'error') throwCompareError(res.error)
  return res.data
}

/** A window of one side's display rows; may be shorter than asked, empty past the end. */
export async function compareGetLines(
  sessionId: string,
  side: CompareSide,
  fromRow: number,
  count: number,
): Promise<CompareLinesChunk> {
  const res = await commands.compareGetLines(sessionId, side, fromRow, count)
  if (res.status === 'error') throwCompareError(res.error)
  return res.data
}

/** The segments overlapping rows `[fromRow, toRow)` on `axis`, plus one either side. */
export async function compareGetSegments(
  sessionId: string,
  axis: CompareAxis,
  fromRow: number,
  toRow: number,
): Promise<CompareSegmentsChunk> {
  const res = await commands.compareGetSegments(sessionId, axis, fromRow, toRow)
  if (res.status === 'error') throwCompareError(res.error)
  return res.data
}

/** Re-lays out the compare with `view` (re-diffing when an `ignore*` option changed). */
export async function compareSetView(sessionId: string, view: CompareView): Promise<CompareLayout> {
  const res = await commands.compareSetView(sessionId, view)
  if (res.status === 'error') throwCompareError(res.error)
  return res.data
}

/** Up to 64 KiB of one side's bytes, for the binary view. */
export async function compareGetBytes(
  sessionId: string,
  side: CompareSide,
  offset: number,
  count: number,
): Promise<number[]> {
  const res = await commands.compareGetBytes(sessionId, side, offset, count)
  if (res.status === 'error') throwCompareError(res.error)
  return res.data
}

/** The next (or previous) change block starting strictly after (or before) `fromRow` on `axis`, or `null` at the edge. */
export async function compareFindChange(
  sessionId: string,
  axis: CompareAxis,
  fromRow: number,
  forward: boolean,
): Promise<CompareChangeTarget | null> {
  const res = await commands.compareFindChange(sessionId, axis, fromRow, forward)
  if (res.status === 'error') throwCompareError(res.error)
  return res.data
}

/** Frees the compare session (its temps go with it). */
export async function compareClose(sessionId: string): Promise<void> {
  const res = await commands.compareClose(sessionId)
  if (res.status === 'error') throwCompareError(res.error)
}

/** The view a compare window opens with: everything folded, nothing ignored. */
export const DEFAULT_COMPARE_VIEW: CompareView = {
  ignoreWhitespace: false,
  ignoreLineEndings: false,
  showAll: false,
  expandedFolds: [],
}
