import { describe, expect, it } from 'vitest'
import { checkingFilesText, scanFileTotal, scanProgress } from './scan-progress'

describe('scanFileTotal', () => {
  it('prefers the index total, which covers folders too', () => {
    expect(scanFileTotal({ indexed: 5_000, fileCount: 3, folderCount: 2 })).toBe(5_000)
  })

  it('knows a files-only selection from the pane alone', () => {
    expect(scanFileTotal({ indexed: null, fileCount: 200_000, folderCount: 0 })).toBe(200_000)
  })

  it('has no honest total for an unindexed folder', () => {
    expect(scanFileTotal({ indexed: null, fileCount: 10, folderCount: 1 })).toBeNull()
  })

  it('has none for a copy that takes only some of the files', () => {
    expect(scanFileTotal({ indexed: 5_000, fileCount: 3, folderCount: 0, onlySome: true })).toBeNull()
  })

  it('has none without a selection count either', () => {
    expect(scanFileTotal({ indexed: null })).toBeNull()
    expect(scanFileTotal({ indexed: null, fileCount: 0, folderCount: 0 })).toBeNull()
  })
})

describe('checkingFilesText', () => {
  it('says how far a compress is with the files its dialog counted', () => {
    expect(checkingFilesText({ countedBefore: true, filesFound: 120_000, total: 600_000 })).toBe(
      'Checking the files: 120,000 of 600,000',
    )
  })

  it('leaves every other scan to the plain words', () => {
    expect(checkingFilesText({ countedBefore: false, filesFound: 120_000, total: 600_000 })).toBeNull()
    expect(checkingFilesText({ countedBefore: true, filesFound: 700_000, total: null })).toBeNull()
  })
})

describe('scanProgress', () => {
  it('shows no bar and no ETA without a total', () => {
    expect(scanProgress({ filesFound: 10, total: null, filesPerSecond: 100 })).toEqual({
      fraction: null,
      etaSeconds: null,
    })
  })

  it('fills toward the total, with the time the rest takes at the current rate', () => {
    expect(scanProgress({ filesFound: 50_000, total: 200_000, filesPerSecond: 10_000 })).toEqual({
      fraction: 0.25,
      etaSeconds: 15,
    })
  })

  it('shows the bar but no ETA until a rate exists', () => {
    expect(scanProgress({ filesFound: 0, total: 100, filesPerSecond: null })).toEqual({
      fraction: 0,
      etaSeconds: null,
    })
    expect(scanProgress({ filesFound: 5, total: 100, filesPerSecond: 0 }).etaSeconds).toBeNull()
  })

  it('caps at full and drops the ETA once the walk passes the total', () => {
    expect(scanProgress({ filesFound: 120, total: 100, filesPerSecond: 50 })).toEqual({
      fraction: 1,
      etaSeconds: null,
    })
  })

  it('rounds a fraction of a second up, so it never says 0 s while files remain', () => {
    expect(scanProgress({ filesFound: 99, total: 100, filesPerSecond: 1_000 }).etaSeconds).toBe(1)
  })
})
