import { describe, it, expect, vi } from 'vitest'
import { takeTypedPattern } from './typed-pattern'

function jump(buffer: string) {
  return { buffer, clearJumpState: vi.fn() }
}

function filter(name: string, tags = '') {
  return { split: () => ({ tags, name }) }
}

/**
 * What quick find (⌘⇧F) carries into the search: whatever the person typed in the pane, in
 * either typing mode. Filter is the default mode, so reading only the jump buffer would hand
 * the search nothing for most people.
 */
describe('takeTypedPattern', () => {
  it('takes the quick filter pattern and leaves the filter on', () => {
    const j = jump('')
    expect(takeTypedPattern(filter('rep'), j)).toBe('rep')
    // The search-results pane it opens starts its own listing, and a search that finds
    // nothing should leave the person's filter where it was.
    expect(j.clearJumpState).not.toHaveBeenCalled()
  })

  it('takes the jump buffer whole and clears it, so the indicator goes and the next key starts fresh', () => {
    const j = jump('rep')
    expect(takeTypedPattern(filter(''), j)).toBe('rep')
    expect(j.clearJumpState).toHaveBeenCalledTimes(1)
  })

  it('leaves the tags behind, which a search cannot ask for', () => {
    expect(takeTypedPattern(filter('rep', 'tag:red '), jump(''))).toBe('rep')
    expect(takeTypedPattern(filter('', 'tag:red '), jump('pe'))).toBe('pe')
  })

  it('answers empty when nothing was typed', () => {
    expect(takeTypedPattern(filter(''), jump(''))).toBe('')
  })
})
