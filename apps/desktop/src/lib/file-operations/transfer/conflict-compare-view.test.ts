/**
 * What the clash prompt's "Compare contents" line shows (`conflict-compare-view.ts`):
 * offered only where it can say something, and only ever about the clash on screen.
 */

import { describe, it, expect } from 'vitest'
import type { ConflictCompareStatus } from '#lib/tauri-commands/index.js'
import { compareFraction, compareVerdictKey, compareViewFor } from './conflict-compare-view'

function status(overrides: Partial<ConflictCompareStatus> = {}): ConflictCompareStatus {
  return { conflictId: 3, bytesCompared: 0, totalBytes: 1_000, verdict: null, ...overrides }
}

const OFFERED = { comparable: true, sizesDiffer: false, conflictId: 3 }

describe('compareViewFor', () => {
  it('offers nothing for a clash the engine can’t compare, or whose sizes already differ', () => {
    expect(compareViewFor({ ...OFFERED, comparable: false, status: null })).toEqual({ kind: 'unavailable' })
    expect(compareViewFor({ ...OFFERED, sizesDiffer: true, status: null })).toEqual({ kind: 'unavailable' })
    // Even a verdict held for this clash stays unsaid once nothing is offered.
    expect(compareViewFor({ ...OFFERED, sizesDiffer: true, status: status({ verdict: { type: 'same' } }) })).toEqual({
      kind: 'unavailable',
    })
  })

  it('offers the button while nothing was compared here', () => {
    expect(compareViewFor({ ...OFFERED, status: null })).toEqual({ kind: 'idle' })
  })

  it('reads a comparison of ANOTHER clash as never compared here', () => {
    expect(compareViewFor({ ...OFFERED, status: status({ conflictId: 2, verdict: { type: 'same' } }) })).toEqual({
      kind: 'idle',
    })
    expect(compareViewFor({ ...OFFERED, status: status({ conflictId: 4 }) })).toEqual({ kind: 'idle' })
  })

  it('shows a run with its progress', () => {
    expect(compareViewFor({ ...OFFERED, status: status({ bytesCompared: 400 }) })).toEqual({
      kind: 'running',
      bytesCompared: 400,
      totalBytes: 1_000,
    })
  })

  it('offers the button again after a stop, which is not an answer', () => {
    expect(compareViewFor({ ...OFFERED, status: status({ verdict: { type: 'cancelled' } }) })).toEqual({
      kind: 'idle',
    })
  })

  it('maps each verdict to its own view', () => {
    expect(compareViewFor({ ...OFFERED, status: status({ verdict: { type: 'same' } }) })).toEqual({ kind: 'same' })
    expect(compareViewFor({ ...OFFERED, status: status({ verdict: { type: 'differs' } }) })).toEqual({
      kind: 'differs',
    })
    expect(
      compareViewFor({ ...OFFERED, status: status({ verdict: { type: 'unreadable', side: 'destination' } }) }),
    ).toEqual({ kind: 'unreadable', side: 'destination' })
  })
})

describe('compareFraction', () => {
  it('fills the bar by the share compared, capped at full', () => {
    expect(compareFraction({ bytesCompared: 250, totalBytes: 1_000 })).toBe(0.25)
    expect(compareFraction({ bytesCompared: 2_000, totalBytes: 1_000 })).toBe(1)
  })

  it('reads an unknown or empty total as not started, never a division by zero', () => {
    expect(compareFraction({ bytesCompared: 250, totalBytes: null })).toBe(0)
    expect(compareFraction({ bytesCompared: 0, totalBytes: 0 })).toBe(0)
  })
})

describe('compareVerdictKey', () => {
  it('has a sentence for each verdict and none while there is nothing to say', () => {
    expect(compareVerdictKey({ kind: 'same' })).toBe('fileOperations.transferProgress.compareSame')
    expect(compareVerdictKey({ kind: 'differs' })).toBe('fileOperations.transferProgress.compareDiffers')
    expect(compareVerdictKey({ kind: 'idle' })).toBeNull()
    expect(compareVerdictKey({ kind: 'running', bytesCompared: 0, totalBytes: null })).toBeNull()
    expect(compareVerdictKey({ kind: 'unavailable' })).toBeNull()
  })

  it('names WHICH file couldn’t be read: the source is the new one', () => {
    expect(compareVerdictKey({ kind: 'unreadable', side: 'source' })).toBe(
      'fileOperations.transferProgress.compareUnreadableNew',
    )
    expect(compareVerdictKey({ kind: 'unreadable', side: 'destination' })).toBe(
      'fileOperations.transferProgress.compareUnreadableExisting',
    )
  })
})
