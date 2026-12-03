/** The current change's facts: when a block counts as on screen, which of its rows carry the mark, and which change a scrollbar tick names. */
import { describe, expect, it } from 'vitest'
import { bucketRows, currentRowMark, rangeInView } from './compare-navigation'
import { rulerTicks, tickAt } from './compare-text'

describe('rangeInView', () => {
  it('counts a block on screen while any of its rows is', () => {
    expect(rangeInView({ start: 10, end: 14 }, 0, 11)).toBe(true)
    expect(rangeInView({ start: 10, end: 14 }, 13.5, 20)).toBe(true)
    expect(rangeInView({ start: 10, end: 14 }, 14, 20)).toBe(false)
    expect(rangeInView({ start: 10, end: 14 }, 0, 10)).toBe(false)
  })

  it('counts an insertion point on screen while its line is', () => {
    expect(rangeInView({ start: 5, end: 5 }, 0, 5)).toBe(true)
    expect(rangeInView({ start: 5, end: 5 }, 5, 10)).toBe(true)
    expect(rangeInView({ start: 5, end: 5 }, 5.5, 10)).toBe(false)
  })
})

describe('currentRowMark', () => {
  it('marks the block’s rows, its first and last with their edges', () => {
    const range = { start: 3, end: 6 }
    expect([2, 3, 4, 5, 6].map((row) => currentRowMark(range, row))).toEqual([
      null,
      { first: true, last: false },
      { first: false, last: false },
      { first: false, last: true },
      null,
    ])
    expect(currentRowMark({ start: 7, end: 8 }, 7)).toEqual({ first: true, last: true })
    expect(currentRowMark({ start: 7, end: 7 }, 7)).toBeNull()
  })
})

describe('scrollbar ticks', () => {
  it('names the rows a ruler bucket covers, as Rust buckets them', () => {
    // 10 rows over 4 buckets: row r is in bucket floor(r * 4 / 10).
    expect([0, 1, 2, 3].map((index) => bucketRows(index, 4, 10))).toEqual([
      { from: 0, to: 3 },
      { from: 3, to: 5 },
      { from: 5, to: 8 },
      { from: 8, to: 10 },
    ])
  })

  it('finds the tick under a press, with a little slack around a thin one', () => {
    const ticks = rulerTicks([null, 'modified', null, null, 'deleted', null, null, null, null, null])
    expect(tickAt(ticks, 0.15, 0)?.index).toBe(1)
    expect(tickAt(ticks, 0.21, 0.02)?.index).toBe(1)
    expect(tickAt(ticks, 0.3, 0.02)).toBeUndefined()
    expect(tickAt(ticks, 0.45, 0)?.index).toBe(4)
  })
})
