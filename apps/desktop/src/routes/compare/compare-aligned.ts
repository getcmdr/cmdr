/**
 * The aligned layout's rows: each segment takes `max(left, right)` aligned rows (a fold takes one),
 * and the shorter side of a block is padded with filler rows after its own. This maps an aligned
 * row to the side rows it shows, over the cached segments. Pure (`compare-aligned.test.ts`).
 */
import type { CompareSegment, CompareSegmentKind, CompareSide } from '#lib/tauri-commands/index.js'
import { mapRow, segmentIndexAt } from './compare-sync'

export interface AlignedRow {
  kind: CompareSegmentKind
  /** The left row drawn on this aligned row, or `null` for a filler. */
  left: number | null
  right: number | null
}

/** What aligned row `row` shows on each side, or `null` while no cached segment holds it. */
export function alignedRowAt(segments: readonly CompareSegment[], row: number): AlignedRow | null {
  const index = segmentIndexAt(segments, 'aligned', row)
  if (index === -1) return null
  const segment = segments[index]
  const offset = row - segment.aligned.start
  const sideRow = (side: CompareSide): number | null => {
    const range = segment[side]
    return offset < range.end - range.start ? range.start + offset : null
  }
  return { kind: segment.kind, left: sideRow('left'), right: sideRow('right') }
}

/** The side rows `[from, to)` that aligned rows `[alignedFrom, alignedTo)` draw, for the line caches. */
export function sideWindowFor({
  segments,
  side,
  alignedFrom,
  alignedTo,
}: {
  segments: readonly CompareSegment[]
  side: CompareSide
  alignedFrom: number
  alignedTo: number
}): { from: number; to: number } {
  const from = Math.floor(mapRow({ segments, from: 'aligned', to: side, row: alignedFrom }))
  const to = Math.ceil(mapRow({ segments, from: 'aligned', to: side, row: alignedTo }))
  return { from: Math.max(0, from), to: Math.max(from, to) }
}
