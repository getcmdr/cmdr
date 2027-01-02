import { describe, expect, it } from 'vitest'
import { searchAutoApplyDelayMs } from './auto-apply-delay'

describe('searchAutoApplyDelayMs', () => {
  it('is short from two letters', () => {
    for (const query of ['re', 'report', 'a b', '"re', '*.pdf', '\u{1F600}\u{1F600}']) {
      expect(searchAutoApplyDelayMs(query), query).toBe(200)
    }
  })

  it('waits a second for a lone letter, or a filter with nothing typed', () => {
    for (const query of ['', 'r', '"r', ' r ', '"', '\u{1F600}']) {
      expect(searchAutoApplyDelayMs(query), query).toBe(1000)
    }
  })
})
