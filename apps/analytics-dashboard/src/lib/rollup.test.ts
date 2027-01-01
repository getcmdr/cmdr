import { describe, expect, it } from 'vitest'
import { freshnessText, rollupToday, staleText } from './rollup.js'

const rollup = { through: '2026-12-31', computedAt: '2027-01-01T03:45:12.000Z', stale: false }

describe('the rollup’s freshness', () => {
  it('names the last day counted and when', () => {
    expect(freshnessText(rollup)).toBe('Through 2026-12-31 (UTC), counted 2027-01-01 03:45 UTC')
  })

  it('warns on stale numbers alone, naming the day they stop at', () => {
    expect(staleText(rollup)).toBeNull()
    expect(staleText({ ...rollup, stale: true })).toContain('they stop at 2026-12-31')
  })

  it('takes the day after the last one counted as the stats’ today', () => {
    expect(rollupToday(rollup)).toBe('2027-01-01')
  })
})
