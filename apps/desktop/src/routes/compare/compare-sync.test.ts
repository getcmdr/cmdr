/** The row mapping between the left, right, and aligned axes, and the connected layout's follow rule. */
import { describe, expect, it } from 'vitest'
import type { CompareSegment } from '#lib/tauri-commands/index.js'
import { canMap, followerTop, mapRow, mergeChangeBlocks, segmentIndexAt, type SyncSegment } from './compare-sync'

const r = (start: number, end: number) => ({ start, end })
const seg = (left: [number, number], right: [number, number], aligned: [number, number]): SyncSegment => ({
  left: r(...left),
  right: r(...right),
  aligned: r(...aligned),
})

/**
 * Left 20 rows, right 23 rows:
 *  equal    L[0,5)   R[0,5)   A[0,5)
 *  inserted L[5,5)   R[5,8)   A[5,8)
 *  equal    L[5,10)  R[8,13)  A[8,13)
 *  modified L[10,14) R[13,15) A[13,17)
 *  fold     L[14,15) R[15,16) A[17,18)
 *  deleted  L[15,17) R[16,16) A[18,20)
 *  equal    L[17,20) R[16,23) A[20,27)   (ignore whitespace: counts differ)
 */
const SEGMENTS: SyncSegment[] = [
  seg([0, 5], [0, 5], [0, 5]),
  seg([5, 5], [5, 8], [5, 8]),
  seg([5, 10], [8, 13], [8, 13]),
  seg([10, 14], [13, 15], [13, 17]),
  seg([14, 15], [15, 16], [17, 18]),
  seg([15, 17], [16, 16], [18, 20]),
  seg([17, 20], [16, 23], [20, 27]),
]

describe('segmentIndexAt', () => {
  it('finds the segment holding a row, fractional rows included', () => {
    expect(segmentIndexAt(SEGMENTS, 'left', 0)).toBe(0)
    expect(segmentIndexAt(SEGMENTS, 'left', 4.99)).toBe(0)
    expect(segmentIndexAt(SEGMENTS, 'left', 12.5)).toBe(3)
    expect(segmentIndexAt(SEGMENTS, 'aligned', 17)).toBe(4)
  })

  it('gives a row at an insertion point to the segment after the empty range', () => {
    expect(segmentIndexAt(SEGMENTS, 'left', 5)).toBe(2)
    expect(segmentIndexAt(SEGMENTS, 'right', 16)).toBe(6)
  })

  it('answers -1 outside the known segments', () => {
    expect(segmentIndexAt(SEGMENTS, 'left', -1)).toBe(-1)
    expect(segmentIndexAt(SEGMENTS, 'left', 20)).toBe(-1)
    expect(segmentIndexAt([], 'left', 0)).toBe(-1)
  })
})

describe('mapRow between the sides', () => {
  it('maps an equal stretch 1:1, keeping the fraction', () => {
    expect(mapRow({ segments: SEGMENTS, from: 'left', row: 2.5 })).toBe(2.5)
    expect(mapRow({ segments: SEGMENTS, from: 'left', row: 7.25 })).toBe(10.25)
    expect(mapRow({ segments: SEGMENTS, from: 'right', row: 10.25 })).toBe(7.25)
  })

  it('maps a block proportionally', () => {
    // modified L[10,14) ↔ R[13,15): half way down the left is half way down the right.
    expect(mapRow({ segments: SEGMENTS, from: 'left', row: 12 })).toBe(14)
    expect(mapRow({ segments: SEGMENTS, from: 'right', row: 14 })).toBe(12)
  })

  it('crosses a block that is empty on the leading side in one step', () => {
    expect(mapRow({ segments: SEGMENTS, from: 'left', row: 4.5 })).toBe(4.5)
    expect(mapRow({ segments: SEGMENTS, from: 'left', row: 5 })).toBe(8)
  })

  it('squeezes a block onto the insertion point of the side that lacks it', () => {
    expect(mapRow({ segments: SEGMENTS, from: 'right', row: 6.5 })).toBe(5)
    expect(mapRow({ segments: SEGMENTS, from: 'left', row: 16 })).toBe(16)
  })

  it('maps a fold row to the other fold row', () => {
    expect(mapRow({ segments: SEGMENTS, from: 'left', row: 14.5 })).toBe(15.5)
  })

  it('maps an equal stretch whose counts differ linearly', () => {
    // L[17,20) ↔ R[16,23): 3 rows against 7.
    expect(mapRow({ segments: SEGMENTS, from: 'left', row: 18.5 })).toBeCloseTo(16 + (1.5 * 7) / 3)
  })

  it('carries the offset past the edges', () => {
    expect(mapRow({ segments: SEGMENTS, from: 'left', row: 20 })).toBe(23)
    expect(mapRow({ segments: SEGMENTS, from: 'left', row: 21 })).toBe(24)
    expect(mapRow({ segments: SEGMENTS.slice(2), from: 'left', row: 3 })).toBe(6)
  })

  it('is the identity with no segments', () => {
    expect(mapRow({ segments: [], from: 'left', row: 7 })).toBe(7)
  })
})

describe('mapRow to and from the aligned axis', () => {
  it('keeps a side row at its offset in the aligned block', () => {
    expect(mapRow({ segments: SEGMENTS, from: 'left', to: 'aligned', row: 11 })).toBe(14)
    expect(mapRow({ segments: SEGMENTS, from: 'right', to: 'aligned', row: 14 })).toBe(14)
    expect(mapRow({ segments: SEGMENTS, from: 'right', to: 'aligned', row: 6 })).toBe(6)
  })

  it('lands an aligned filler row on the end of the shorter side', () => {
    // A[13,17), right has two rows: aligned 16 is a filler on the right.
    expect(mapRow({ segments: SEGMENTS, from: 'aligned', to: 'right', row: 16 })).toBe(15)
    expect(mapRow({ segments: SEGMENTS, from: 'aligned', to: 'left', row: 6 })).toBe(5)
  })

  it('round-trips a side row through the aligned axis', () => {
    for (const row of [0, 3, 5, 9, 10, 13, 14, 15, 16, 19]) {
      const aligned = mapRow({ segments: SEGMENTS, from: 'left', to: 'aligned', row })
      expect(mapRow({ segments: SEGMENTS, from: 'aligned', to: 'left', row: aligned })).toBe(row)
    }
  })
})

describe('canMap', () => {
  it('needs a holding segment, or the list to reach the edge asked about', () => {
    expect(canMap(SEGMENTS, 'left', 12, 20)).toBe(true)
    expect(canMap(SEGMENTS, 'left', 20, 20)).toBe(true)
    expect(canMap(SEGMENTS.slice(0, 3), 'left', 12, 20)).toBe(false)
    expect(canMap(SEGMENTS.slice(0, 3), 'left', 20, 20)).toBe(false)
    expect(canMap(SEGMENTS.slice(2), 'left', 0, 20)).toBe(false)
    expect(canMap([], 'left', 0, 0)).toBe(true)
  })
})

describe('followerTop', () => {
  const leader = { totalRows: 20, viewportRows: 4 }
  const follower = { totalRows: 23, viewportRows: 4 }
  const follow = (leaderTop: number, segments: SyncSegment[] = SEGMENTS) =>
    followerTop({ segments, from: 'left', to: 'right', leaderTop, leader, follower })

  it('starts both at the top', () => {
    expect(follow(0)).toBe(0)
  })

  it('lines up the top rows', () => {
    expect(follow(7)).toBe(10)
    expect(follow(5)).toBe(8)
  })

  it('takes the follower to its own end when the leader reaches its end', () => {
    expect(follow(16)).toBe(19)
  })

  it('needs no run-ahead when both files end alike', () => {
    const tail = [...SEGMENTS.slice(0, 6), seg([17, 20], [16, 19], [20, 23])]
    expect(
      followerTop({
        segments: tail,
        from: 'left',
        to: 'right',
        leaderTop: 12,
        leader,
        follower: { totalRows: 19, viewportRows: 4 },
      }),
    ).toBe(14)
  })

  it('runs the follower ahead over the leader’s last screenful when the right file ends longer', () => {
    // Right has 7 rows after the deleted block where the left has 3: a shortfall the last screenful makes up.
    const inserted = [...SEGMENTS.slice(0, 6), seg([17, 20], [16, 19], [20, 23]), seg([20, 20], [19, 23], [23, 27])]
    const at = (top: number) =>
      followerTop({ segments: inserted, from: 'left', to: 'right', leaderTop: top, leader, follower })
    expect(at(12)).toBe(14)
    expect(at(14)).toBeCloseTo(15 + 3 * 0.5)
    expect(at(16)).toBe(19)
  })

  it('maps plainly while the segment at the leader’s end is missing', () => {
    expect(follow(15, SEGMENTS.slice(0, 5))).toBe(mapRow({ segments: SEGMENTS.slice(0, 5), from: 'left', row: 15 }))
  })

  describe('a leading block the leader lacks', () => {
    // Right starts with five inserted lines: left L[0,0) R[0,5), then 20 equal lines.
    const leadingInsert = [seg([0, 0], [0, 5], [0, 5]), seg([0, 20], [5, 25], [5, 25])]
    const ins = (top: number) =>
      followerTop({
        segments: leadingInsert,
        from: 'left',
        to: 'right',
        leaderTop: top,
        leader: { totalRows: 20, viewportRows: 4 },
        follower: { totalRows: 25, viewportRows: 4 },
      })

    it('opens the follower at its top, so the block shows', () => {
      expect(ins(0)).toBe(0)
    })

    it('catches up over the leader’s first screenful, then lines the tops up', () => {
      expect(ins(2)).toBeCloseTo(7 - 5 * 0.5)
      expect(ins(4)).toBe(9)
      expect(ins(10)).toBe(15)
    })

    it('mirrors for a leading deletion with the right leading', () => {
      const leadingDelete = [seg([0, 5], [0, 0], [0, 5]), seg([5, 25], [0, 20], [5, 25])]
      const del = (top: number) =>
        followerTop({
          segments: leadingDelete,
          from: 'right',
          to: 'left',
          leaderTop: top,
          leader: { totalRows: 20, viewportRows: 4 },
          follower: { totalRows: 25, viewportRows: 4 },
        })
      expect(del(0)).toBe(0)
      expect(del(4)).toBe(9)
    })

    it('opens the follower at its top when the leader is empty', () => {
      const emptyLeft = [seg([0, 0], [0, 50], [0, 50])]
      expect(
        followerTop({
          segments: emptyLeft,
          from: 'left',
          to: 'right',
          leaderTop: 0,
          leader: { totalRows: 0, viewportRows: 10 },
          follower: { totalRows: 50, viewportRows: 10 },
        }),
      ).toBe(0)
    })

    it('runs both corrections on a leader under two screens long', () => {
      // Left 6 rows, right 5 inserted + 6 equal + 4 inserted: start ramp and end ramp overlap.
      const both = [seg([0, 0], [0, 5], [0, 5]), seg([0, 6], [5, 11], [5, 11]), seg([6, 6], [11, 15], [11, 15])]
      const at = (top: number) =>
        followerTop({
          segments: both,
          from: 'left',
          to: 'right',
          leaderTop: top,
          leader: { totalRows: 6, viewportRows: 4 },
          follower: { totalRows: 15, viewportRows: 4 },
        })
      expect(at(0)).toBe(0)
      expect(at(2)).toBe(11)
    })
  })

  it('clamps to the follower’s range', () => {
    expect(
      followerTop({ segments: SEGMENTS, from: 'right', to: 'left', leaderTop: 19, leader: follower, follower: leader }),
    ).toBe(16)
  })
})

describe('change blocks Rust cut into pair and gap segments', () => {
  const block = (
    kind: CompareSegment['kind'],
    left: [number, number],
    right: [number, number],
    aligned: [number, number],
    change: number | null,
  ): CompareSegment => ({ ...seg(left, right, aligned), kind, change, fold: null })
  // Left line 2 is rewritten as right lines 2–5, its partner the last: a gap of three new lines, then the pair.
  const split = [
    block('equal', [0, 2], [0, 2], [0, 2], null),
    block('modified', [2, 2], [2, 5], [2, 5], 1),
    block('modified', [2, 3], [5, 6], [5, 6], 1),
    block('equal', [3, 20], [6, 23], [6, 23], null),
  ]
  const whole = [
    block('equal', [0, 2], [0, 2], [0, 2], null),
    block('modified', [2, 3], [2, 6], [2, 6], 1),
    block('equal', [3, 20], [6, 23], [6, 23], null),
  ]
  const unmarked = (blocks: CompareSegment[]) => blocks.map((b) => ({ ...b, partial: false }))

  it('merges a block’s segments into one spanning them on every axis', () => {
    expect(mergeChangeBlocks(split)).toEqual(unmarked(whole))
  })

  it('keeps the connected follow exactly as for the whole block', () => {
    const leader = { totalRows: 20, viewportRows: 4 }
    const follower = { totalRows: 23, viewportRows: 4 }
    for (const leaderTop of [0, 1, 2, 2.5, 3, 7, 16]) {
      const at = (segments: readonly SyncSegment[]) =>
        followerTop({ segments, from: 'left', to: 'right', leaderTop, leader, follower })
      expect(at(mergeChangeBlocks(split))).toBe(at(whole))
    }
  })

  it('marks a block cut by the edge of what’s cached as partial', () => {
    expect(mergeChangeBlocks(split.slice(0, 2), 23).at(-1)?.partial).toBe(true)
    expect(mergeChangeBlocks(split.slice(2), 23)[0].partial).toBe(true)
    expect(mergeChangeBlocks(split, 23).every((b) => !b.partial)).toBe(true)
  })
})
