import { describe, expect, it } from 'vitest'
import { crossedMilestone, progressFraction } from './progress-milestones'

describe('crossedMilestone', () => {
  it('says nothing before the first quarter', () => {
    expect(crossedMilestone(0, 0.24)).toBeNull()
  })

  it('says a quarter once the work reaches it', () => {
    expect(crossedMilestone(0, 0.25)).toBe(25)
  })

  it('says only the highest milestone a jump crossed, so a fast copy is one line', () => {
    expect(crossedMilestone(0, 0.8)).toBe(75)
  })

  it('never repeats the milestone it last said', () => {
    expect(crossedMilestone(50, 0.6)).toBeNull()
  })

  it('leaves 100% to the done title', () => {
    expect(crossedMilestone(75, 1)).toBeNull()
  })

  it('ignores a fraction that is not a number', () => {
    expect(crossedMilestone(0, Number.NaN)).toBeNull()
  })
})

describe('progressFraction', () => {
  it('follows the bytes when their total is known', () => {
    expect(progressFraction({ bytesDone: 50, bytesTotal: 200, filesDone: 9, filesTotal: 10 })).toBe(0.25)
  })

  it('falls back to the count when the byte total is unknown', () => {
    expect(progressFraction({ bytesDone: 50, bytesTotal: 0, filesDone: 1, filesTotal: 4 })).toBe(0.25)
  })

  it('has no fraction with neither total', () => {
    expect(progressFraction({ bytesDone: 0, bytesTotal: 0, filesDone: 3, filesTotal: 0 })).toBeNull()
  })
})
