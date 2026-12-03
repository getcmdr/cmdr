/** Ribbon geometry: which blocks get one, and the path each draws. */
import { describe, expect, it } from 'vitest'
import type { CompareSegment } from '#lib/tauri-commands/index.js'
import { ribbonBlocks, ribbonGeometry } from './compare-ribbons'

const r = (start: number, end: number) => ({ start, end })
const segment = (
  kind: CompareSegment['kind'],
  left: [number, number],
  right: [number, number],
  change: number | null,
): Pick<CompareSegment, 'kind' | 'left' | 'right' | 'change'> => ({
  kind,
  left: r(...left),
  right: r(...right),
  change,
})

const base = { leftTop: 0, rightTop: 0, rowHeight: 10, width: 40, height: 100 }

describe('ribbonGeometry', () => {
  it('draws only change blocks', () => {
    const ribbons = ribbonGeometry({
      ...base,
      segments: [
        segment('equal', [0, 2], [0, 2], null),
        segment('modified', [2, 4], [2, 3], 1),
        segment('fold', [4, 5], [3, 4], null),
      ],
    })
    expect(ribbons.map((ribbon) => ribbon.kind)).toEqual(['modified'])
  })

  it('joins the left rows to the right rows with flat-ended curves', () => {
    const [ribbon] = ribbonGeometry({ ...base, segments: [segment('modified', [2, 4], [3, 4], 1)] })
    expect(ribbon.fill).toBe('M0 20 C20 20 20 30 40 30 L40 40 C20 40 20 40 0 40 Z')
    expect(ribbon.edges).toBe('M0 20.5 C20 20.5 20 30.5 40 30.5 M0 39.5 C20 39.5 20 39.5 40 39.5')
  })

  it('narrows an inserted block to the insertion line on the left', () => {
    const [ribbon] = ribbonGeometry({ ...base, segments: [segment('inserted', [5, 5], [5, 8], 2)] })
    expect(ribbon.fill).toBe('M0 50 C20 50 20 50 40 50 L40 80 C20 80 20 50 0 50 Z')
    expect(ribbon.edges).toBe('M0 50.5 C20 50.5 20 50.5 40 50.5 M0 50.5 C20 50.5 20 79.5 40 79.5')
  })

  it('follows each side’s own scroll position', () => {
    const [ribbon] = ribbonGeometry({
      ...base,
      leftTop: 1,
      rightTop: 3.5,
      segments: [segment('deleted', [4, 6], [6, 6], 1)],
    })
    expect(ribbon.fill.startsWith('M0 30 C20 30 20 25 40 25')).toBe(true)
  })

  it('skips blocks entirely above or below the strip, keeps one crossing it', () => {
    const segments = [
      segment('modified', [0, 1], [0, 1], 1),
      segment('modified', [50, 60], [2, 3], 2),
      segment('modified', [200, 201], [200, 201], 3),
    ]
    const ribbons = ribbonGeometry({ ...base, leftTop: 10, rightTop: 5, segments })
    expect(ribbons.map((ribbon) => ribbon.change)).toEqual([2])
  })
})

describe('one ribbon per change block', () => {
  // A modified block Rust cut into a gap (three new right lines) and a pair, both numbered 1.
  const split = [
    segment('equal', [0, 2], [0, 2], null),
    segment('modified', [2, 2], [2, 5], 1),
    segment('modified', [2, 3], [5, 6], 1),
    segment('equal', [3, 4], [6, 7], null),
  ]
  const whole = [
    segment('equal', [0, 2], [0, 2], null),
    segment('modified', [2, 3], [2, 6], 1),
    segment('equal', [3, 4], [6, 7], null),
  ]

  it('merges a block’s segments into one spanning them', () => {
    expect(ribbonBlocks(split)).toEqual(whole)
  })

  it('keeps two blocks apart, and unchanged segments as they are', () => {
    const two = [
      segment('modified', [0, 1], [0, 1], 1),
      segment('equal', [1, 2], [1, 2], null),
      segment('modified', [2, 3], [2, 3], 2),
    ]
    expect(ribbonBlocks(two)).toEqual(two)
  })

  it('draws a split block as the one ribbon the whole block draws', () => {
    expect(ribbonGeometry({ ...base, segments: split })).toEqual(ribbonGeometry({ ...base, segments: whole }))
  })
})
