import { afterEach, describe, expect, it } from 'vitest'
import { hasSupportedArchiveExtension } from '../volume/archive-paths'
import { rememberSfxArchive, resetSfxArchivesForTests } from '../volume/confirmed-sfx-archives.svelte'
import { extractSelection, holdsExtractableArchive } from './extractable-archives'

const file = (name: string) => ({
  name,
  path: `/test/${name}`,
  isDirectory: false,
  isArchive: hasSupportedArchiveExtension(name),
})
const folder = (name: string) => ({ name, path: `/test/${name}`, isDirectory: true })

function split(...rows: ReturnType<typeof file | typeof folder>[]) {
  const { archives, skipped } = extractSelection(rows)
  return { archives: archives.map((row) => row.name), skipped }
}

afterEach(resetSfxArchivesForTests)

describe('extractSelection', () => {
  it('takes the archives in order and counts the rest', () => {
    expect(split(file('b.zip'), file('notes.txt'), folder('docs'), file('a.tar.gz'))).toEqual({
      archives: ['b.zip', 'a.tar.gz'],
      skipped: 2,
    })
  })

  it('never takes a folder named like an archive', () => {
    expect(split(folder('photos.zip'))).toEqual({ archives: [], skipped: 1 })
  })

  it('takes a document only when it is the one picked row', () => {
    expect(split(file('report.docx'))).toEqual({ archives: ['report.docx'], skipped: 0 })
    expect(split(file('report.docx'), file('a.zip'))).toEqual({ archives: ['a.zip'], skipped: 1 })
    expect(split(file('one.jar'), file('two.jar'))).toEqual({ archives: [], skipped: 2 })
  })

  it.each([
    [['big.part1.rar', 'big.part2.rar', 'big.part3.rar'], 'big.part1.rar'],
    [['Big.part02.rar', 'Big.part01.rar'], 'Big.part01.rar'],
    [['big.rar', 'big.r00', 'big.r01'], 'big.rar'],
  ])('takes a split RAR set once, with no part counted as skipped: %j', (names, first) => {
    expect(split(...names.map(file))).toEqual({ archives: [first], skipped: 0 })
  })

  it.each([
    ['big.part1.exe', 'big.part2.rar'],
    ['big.exe', 'big.r00'],
  ])('takes a set that opens itself once too: %s and %s', (first, later) => {
    rememberSfxArchive(`/test/${first}`)
    expect(split(file(first), file(later))).toEqual({ archives: [first], skipped: 0 })
  })

  it('counts a later part whose first part is not picked', () => {
    expect(split(file('big.part2.rar'), file('a.zip'))).toEqual({ archives: ['a.zip'], skipped: 1 })
  })

  it('takes an .exe only once its bytes were confirmed', () => {
    expect(split(file('setup.exe'))).toEqual({ archives: [], skipped: 1 })
    rememberSfxArchive('/test/setup.exe')
    expect(split(file('setup.exe'))).toEqual({ archives: ['setup.exe'], skipped: 0 })
  })
})

describe('holdsExtractableArchive', () => {
  it('agrees with the split', () => {
    for (const rows of [[], [file('a.txt')], [file('a.docx')], [file('a.docx'), file('b.txt')], [file('a.zip')]]) {
      expect(holdsExtractableArchive(rows)).toBe(extractSelection(rows).archives.length > 0)
    }
  })
})
