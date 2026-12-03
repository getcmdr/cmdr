/** Aligned rows over segments: which side row each draws, and where the fillers go. */
import { describe, expect, it } from 'vitest'
import type { CompareSegment } from '#lib/tauri-commands/index.js'
import { alignedRowAt, sideWindowFor } from './compare-aligned'

const r = (start: number, end: number) => ({ start, end })
const seg = (
  kind: CompareSegment['kind'],
  left: [number, number],
  right: [number, number],
  aligned: [number, number],
): CompareSegment => ({
  kind,
  left: r(...left),
  right: r(...right),
  aligned: r(...aligned),
  change: null,
  fold: null,
})

const SEGMENTS: CompareSegment[] = [
  seg('equal', [0, 2], [0, 2], [0, 2]),
  seg('inserted', [2, 2], [2, 4], [2, 4]),
  seg('modified', [2, 5], [4, 5], [4, 7]),
  seg('fold', [5, 6], [5, 6], [7, 8]),
  seg('deleted', [6, 8], [6, 6], [8, 10]),
  seg('equal', [8, 9], [6, 7], [10, 11]),
]

describe('alignedRowAt', () => {
  it('draws both sides on an equal row', () => {
    expect(alignedRowAt(SEGMENTS, 1)).toEqual({ kind: 'equal', left: 1, right: 1 })
  })

  it('pads the left of an inserted block with fillers', () => {
    expect(alignedRowAt(SEGMENTS, 2)).toEqual({ kind: 'inserted', left: null, right: 2 })
    expect(alignedRowAt(SEGMENTS, 3)).toEqual({ kind: 'inserted', left: null, right: 3 })
  })

  it('puts the shorter side of a modified block first, then its fillers', () => {
    expect(alignedRowAt(SEGMENTS, 4)).toEqual({ kind: 'modified', left: 2, right: 4 })
    expect(alignedRowAt(SEGMENTS, 5)).toEqual({ kind: 'modified', left: 3, right: null })
    expect(alignedRowAt(SEGMENTS, 6)).toEqual({ kind: 'modified', left: 4, right: null })
  })

  it('gives a fold one row on each side', () => {
    expect(alignedRowAt(SEGMENTS, 7)).toEqual({ kind: 'fold', left: 5, right: 5 })
  })

  it('pads the right of a deleted block', () => {
    expect(alignedRowAt(SEGMENTS, 9)).toEqual({ kind: 'deleted', left: 7, right: null })
  })

  it('answers null outside the cached segments', () => {
    expect(alignedRowAt(SEGMENTS, 11)).toBeNull()
    expect(alignedRowAt([], 0)).toBeNull()
  })
})

describe('sideWindowFor', () => {
  it('maps an aligned window to the side rows it draws', () => {
    expect(sideWindowFor({ segments: SEGMENTS, side: 'left', alignedFrom: 2, alignedTo: 8 })).toEqual({
      from: 2,
      to: 6,
    })
    expect(sideWindowFor({ segments: SEGMENTS, side: 'right', alignedFrom: 5, alignedTo: 11 })).toEqual({
      from: 5,
      to: 7,
    })
  })
})

describe('a modified block cut into pair and gap segments', () => {
  // Left line 2 rewritten as right lines 2–5, its partner the last: three fillers above the left line.
  const split: CompareSegment[] = [
    seg('equal', [0, 2], [0, 2], [0, 2]),
    { ...seg('modified', [2, 2], [2, 5], [2, 5]), change: 1 },
    { ...seg('modified', [2, 3], [5, 6], [5, 6]), change: 1 },
    seg('equal', [3, 4], [6, 7], [6, 7]),
  ]

  it('puts the fillers above the paired line, so it faces its partner', () => {
    const rows = [2, 3, 4, 5].map((row) => alignedRowAt(split, row))
    expect(rows.map((row) => row?.left)).toEqual([null, null, null, 2])
    expect(rows.map((row) => row?.right)).toEqual([2, 3, 4, 5])
  })
})
