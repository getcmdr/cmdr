/**
 * The row mapping both text layouts stand on: segments partition the left rows, the right rows,
 * and the aligned rows alike, in file order, so a position on one axis maps to the others through
 * the segment that holds it. Pure, so every edge (empty ranges, folds, before the first known
 * segment, past the last) is unit-tested on its own (`compare-sync.test.ts`).
 *
 * Mapping inside a segment:
 * - left ↔ right: linear. An equal stretch with equal counts maps 1:1; a block maps proportionally,
 *   so the follower glides through it while the leader crosses it.
 * - side ↔ aligned: by offset. A side's rows sit at the TOP of the segment's aligned rows (its
 *   fillers come after them), so a side row keeps its offset, and an aligned row past the side's
 *   last row lands at that side's end of the block.
 *
 * The connected layout scrolls each side on its own and keeps the other in step through
 * `followerTop` (the leader is whichever side the person scrolled last). It maps through whole
 * change BLOCKS (`mergeChangeBlocks`): Rust cuts a modified block into pair and gap segments for
 * the aligned layout, and the connected one glides through the block as one, as it always did.
 */
import type { CompareAxis, CompareSegment, RowRange } from '#lib/tauri-commands/index.js'

/** What the mapping reads of a segment: its range on each axis. */
export type SyncSegment = Pick<CompareSegment, 'left' | 'right' | 'aligned'>

/** A cached change block that runs past the cached segments: its ranges are only the cached part. */
export type BlockSegment = CompareSegment & { partial: boolean }

/**
 * The segments with each change block's consecutive segments (Rust's pair and gap segments of a
 * modified block, which share its number) merged into one spanning them all, in file order. A
 * block at the edge of the cached segments may go on past them: with `alignedRows` (the layout's
 * total), such a block is marked `partial`, as is one a hole in the cache cuts.
 */
export function mergeChangeBlocks(segments: readonly CompareSegment[], alignedRows?: number): BlockSegment[] {
  const out: BlockSegment[] = []
  for (const [index, segment] of segments.entries()) {
    const last = out.at(-1)
    const joins =
      last !== undefined &&
      segment.change !== null &&
      last.change === segment.change &&
      last.aligned.end === segment.aligned.start
    if (!joins) {
      const before = segments[index - 1] as CompareSegment | undefined
      const cutAtStart =
        segment.change !== null &&
        segment.aligned.start > 0 &&
        (before === undefined || before.aligned.end !== segment.aligned.start)
      out.push({ ...segment, partial: alignedRows !== undefined && cutAtStart })
      continue
    }
    out[out.length - 1] = {
      ...last,
      left: { start: last.left.start, end: segment.left.end },
      right: { start: last.right.start, end: segment.right.end },
      aligned: { start: last.aligned.start, end: segment.aligned.end },
    }
  }
  if (alignedRows !== undefined) markCutEnds(out, alignedRows)
  return out
}

/** Marks a block `partial` when nothing cached follows it and it ends short of the last row. */
function markCutEnds(blocks: BlockSegment[], alignedRows: number): void {
  for (const [index, block] of blocks.entries()) {
    if (block.change === null || block.aligned.end >= alignedRows) continue
    const after = blocks[index + 1] as BlockSegment | undefined
    if (after === undefined || after.aligned.start !== block.aligned.end) block.partial = true
  }
}

export function rangeOn(segment: SyncSegment, axis: CompareAxis): RowRange {
  return segment[axis]
}

/**
 * The index of the segment whose range on `axis` holds `row` (`start <= row < end`), or -1 when no
 * known segment does. An empty range holds nothing: a row at an insertion point belongs to the
 * segment after it.
 */
export function segmentIndexAt(segments: readonly SyncSegment[], axis: CompareAxis, row: number): number {
  let lo = 0
  let hi = segments.length - 1
  let found = -1
  // The last segment that starts at or before `row`; ties (an empty range, then the one after it) go to the later one.
  while (lo <= hi) {
    const mid = (lo + hi) >> 1
    if (rangeOn(segments[mid], axis).start <= row) {
      found = mid
      lo = mid + 1
    } else {
      hi = mid - 1
    }
  }
  if (found === -1) return -1
  const range = rangeOn(segments[found], axis)
  return row < range.end ? found : -1
}

/**
 * Maps `row` (fractional) on axis `from` to axis `to` (by default the other side). Outside the
 * known segments the offset from the nearest known edge carries over, which is exact before the
 * first segment and after the last of a complete list.
 */
export function mapRow({
  segments,
  from,
  to = from === 'left' ? 'right' : 'left',
  row,
}: {
  segments: readonly SyncSegment[]
  from: CompareAxis
  to?: CompareAxis
  row: number
}): number {
  if (segments.length === 0 || from === to) return row
  const index = segmentIndexAt(segments, from, row)
  if (index === -1) {
    const first = segments[0]
    const firstFrom = rangeOn(first, from)
    if (row < firstFrom.start) return rangeOn(first, to).start - (firstFrom.start - row)
    const before = lastEndingAtOrBefore(segments, from, row)
    return rangeOn(before, to).end + (row - rangeOn(before, from).end)
  }
  const fromRange = rangeOn(segments[index], from)
  const toRange = rangeOn(segments[index], to)
  const offset = row - fromRange.start
  const toLength = toRange.end - toRange.start
  if (from === 'aligned' || to === 'aligned') return toRange.start + Math.min(offset, toLength)
  return toRange.start + (offset * toLength) / (fromRange.end - fromRange.start)
}

function lastEndingAtOrBefore(segments: readonly SyncSegment[], axis: CompareAxis, row: number): SyncSegment {
  for (let i = segments.length - 1; i >= 0; i--) {
    if (rangeOn(segments[i], axis).end <= row) return segments[i]
  }
  return segments[0]
}

/**
 * Whether `mapRow` answers exactly for `row` with these segments: a segment holds it, or it lies
 * before row 0 or at/after `totalRows` and the list reaches that edge.
 */
export function canMap(segments: readonly SyncSegment[], axis: CompareAxis, row: number, totalRows: number): boolean {
  if (segments.length === 0) return totalRows === 0
  if (row >= totalRows) return rangeOn(segments[segments.length - 1], axis).end >= totalRows
  if (row < 0) return rangeOn(segments[0], axis).start <= 0
  return segmentIndexAt(segments, axis, row) !== -1
}

/** A scroller's size in rows: all of it, and how many fit (fractional). */
export interface ScrollExtent {
  totalRows: number
  viewportRows: number
}

export function maxTopOf({ totalRows, viewportRows }: ScrollExtent): number {
  return Math.max(0, totalRows - viewportRows)
}

/**
 * The follower's top row for the leader at `leaderTop`: the leader's top row mapped across, so the
 * top rows line up (which is what lines up the two starts of a change block a jump scrolls to).
 *
 * Two corrections, one at each end:
 * - Start: a block the leader lacks at the very top (the follower's file starts with lines the
 *   leader's doesn't have) sits at the leader's row 0, so a plain map would put the follower past
 *   it. The leader at its top puts the follower at its top, and over the leader's first screenful
 *   the follower catches up by that head start, so the block shows and stays reachable. An empty
 *   leader is one such block.
 * - End: when the files end differently, the leader's last position maps short of the follower's
 *   own end, and the follower's last rows could never show. Over the leader's last screenful the
 *   follower then runs ahead by that shortfall, reaching its own end exactly when the leader
 *   reaches its.
 *
 * Each needs the segment at its edge; without it the plain mapping stands until it arrives.
 */
export function followerTop({
  segments,
  from,
  to,
  leaderTop,
  leader,
  follower,
}: {
  segments: readonly SyncSegment[]
  from: CompareAxis
  to: CompareAxis
  leaderTop: number
  leader: ScrollExtent
  follower: ScrollExtent
}): number {
  if (leaderTop <= 0 || leader.totalRows === 0) return 0
  const clamp = (top: number) => Math.max(0, Math.min(top, maxTopOf(follower)))
  const leaderMax = maxTopOf(leader)
  return clamp(
    mapRow({ segments, from, to, row: leaderTop }) -
      headStart(segments, from, to, leaderTop, leader, leaderMax) +
      tailRunAhead(segments, from, to, leaderTop, leader, follower, leaderMax),
  )
}

/** How far behind its plain mapping the follower stays: the head start, shrinking to 0 over the leader's first screenful. */
function headStart(
  segments: readonly SyncSegment[],
  from: CompareAxis,
  to: CompareAxis,
  leaderTop: number,
  leader: ScrollExtent,
  leaderMax: number,
): number {
  const rampEnd = Math.min(leader.viewportRows, leaderMax)
  if (leaderTop >= rampEnd || !canMap(segments, from, 0, leader.totalRows)) return 0
  const head = mapRow({ segments, from, to, row: 0 })
  if (head <= 0) return 0
  return head * (1 - leaderTop / rampEnd)
}

/** How far ahead of its plain mapping the follower runs: the end shortfall, growing from 0 over the leader's last screenful. */
function tailRunAhead(
  segments: readonly SyncSegment[],
  from: CompareAxis,
  to: CompareAxis,
  leaderTop: number,
  leader: ScrollExtent,
  follower: ScrollExtent,
  leaderMax: number,
): number {
  const rampStart = Math.max(0, leaderMax - leader.viewportRows)
  if (leaderTop <= rampStart || leaderMax <= rampStart || !canMap(segments, from, leaderMax, leader.totalRows)) return 0
  const shortfall = maxTopOf(follower) - mapRow({ segments, from, to, row: leaderMax })
  if (shortfall <= 0) return 0
  return shortfall * Math.min(1, (leaderTop - rampStart) / (leaderMax - rampStart))
}
