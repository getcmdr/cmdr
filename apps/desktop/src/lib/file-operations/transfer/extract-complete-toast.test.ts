import { afterAll, beforeAll, describe, expect, it } from 'vitest'
import { _setLocaleForTests } from '#lib/intl/locale.js'
import { composeTransferCompleteToast, planCompletionToasts } from './transfer-complete-toast'
import { doneTitle } from './transfer-done-summary'

beforeAll(() => {
  _setLocaleForTests('en-US')
})
afterAll(() => {
  _setLocaleForTests(null)
})

const extracted = (filesProcessed: number, filesSkipped = 0) => ({
  operationType: 'copy' as const,
  extractedArchive: 'photos.zip',
  filesProcessed,
  filesSkipped,
})

describe('the toast of a finished extract', () => {
  it('names the archive, and never calls it a copy', () => {
    expect(composeTransferCompleteToast(extracted(1))).toBe('Extracted 1 file from “photos.zip”.')
    expect(composeTransferCompleteToast(extracted(1_234))).toBe('Extracted 1,234 files from “photos.zip”.')
  })

  it('says there were no files, which holds for an empty archive and for one of empty folders alike', () => {
    expect(composeTransferCompleteToast(extracted(0))).toBe('There were no files to extract from “photos.zip”.')
  })

  it('counts apart what was there already', () => {
    expect(composeTransferCompleteToast(extracted(5, 2))).toBe(
      'Extracted 3 files from “photos.zip”. Skipped 2 files that were already there.',
    )
    expect(composeTransferCompleteToast(extracted(1, 1))).toBe(
      'Extracted nothing from “photos.zip”. Skipped 1 file that was already there.',
    )
  })

  it('leaves a skip with a reason to that reason', () => {
    expect(
      composeTransferCompleteToast({ ...extracted(2, 2), skipReasons: [{ reason: 'nameRefused', count: 2 }] }),
    ).toBe('Extracted nothing from “photos.zip”.\nSkipped 2 items because of names the destination can’t store.')
  })

  it('never says there were no files when some stayed in the archive', () => {
    const said = composeTransferCompleteToast({ ...extracted(0), unlistedInArchive: 1 })
    expect(said).toMatch(/^Extracted nothing from “photos\.zip”\. 1 file is still in the archive/)
  })

  it('is no success when nothing landed, so it speaks where clean completions are silenced', () => {
    const silenced = { keptOpen: false, doneToasts: false }
    for (const nothing of [extracted(0), extracted(3, 3)]) {
      const plan = planCompletionToasts(nothing, silenced)
      expect(plan.level).toBe('info')
      expect(plan.message).not.toBeNull()
    }
    expect(planCompletionToasts(extracted(3), silenced).message).toBeNull()
    expect(planCompletionToasts(extracted(3), { ...silenced, doneToasts: true }).level).toBe('success')
  })

  it('leaves it to the notice when the archive itself had gone', () => {
    const gone = { ...extracted(0), nothingLeft: true }
    expect(planCompletionToasts(gone, { keptOpen: false, doneToasts: true }).message).toBeNull()
  })
})

describe('the title of a finished extract kept open', () => {
  const event = (filesProcessed: number, filesSkipped = 0) => ({
    operationId: 'op-1',
    operationType: 'copy' as const,
    filesProcessed,
    filesSkipped,
    bytesProcessed: 0,
  })

  it('says it extracted', () => {
    expect(doneTitle('copy', event(1_234), { extracted: true })).toBe('Extracted 1,234 files')
    expect(doneTitle('copy', event(1), { extracted: true })).toBe('Extracted 1 file')
    expect(doneTitle('copy', event(0), { extracted: true })).toBe('Nothing extracted')
    expect(doneTitle('copy', event(2, 2), { extracted: true })).toBe('Nothing extracted')
  })
})
