/**
 * The measurers behind manual column widths (#804): each column's drag floor (its
 * header label plus caret room) and the widest visible Name (a border double-click's
 * fit). Uses the same `text.length * 7` stand-in as `measure-column-widths.test.ts`.
 */
import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import type { FileEntry } from '../types'
import { _setMeasureForTests, computeFullListMinWidths, measureFullListNameWidth } from './measure-column-widths'

const fakeMeasure = (text: string): number => text.length * 7

function entry(name: string, extra: Partial<FileEntry> = {}): FileEntry {
  return { name, path: `/x/${name}`, isDirectory: false, ...extra } as FileEntry
}

beforeEach(() => {
  _setMeasureForTests(fakeMeasure)
})
afterEach(() => {
  _setMeasureForTests(null)
})

describe('computeFullListMinWidths', () => {
  it('floors each column at its label plus the caret allowance (12) and the safety pad (2)', () => {
    const min = computeFullListMinWidths({ dateColumn: 'modified' })
    expect(min.name).toBe(4 * 7 + 14) // "Name"
    expect(min.ext).toBe(3 * 7 + 14) // "Ext"
    expect(min.size).toBe(4 * 7 + 14) // "Size"
    // "Modified" + the Sort by chevron (20)
    expect(min.date).toBe(8 * 7 + 14 + 20)
  })

  it('keeps room for the fallback glyph and a kind’s own headers', () => {
    const min = computeFullListMinWidths({
      dateColumn: 'modified',
      dateFallbackGlyph: true,
      extHeader: 'Description',
      dateHeader: 'Last used',
    })
    expect(min.ext).toBe(11 * 7 + 14)
    expect(min.date).toBe(9 * 7 + 14 + 20 + 18)
  })

  it('keeps both split triggers in Name when the extension rides there', () => {
    const min = computeFullListMinWidths({ dateColumn: 'modified', showExtensionInName: true })
    expect(min.name).toBe(4 * 7 + 14 + 8 + (3 * 7 + 14))
  })
})

describe('measureFullListNameWidth', () => {
  it('fits the widest visible name, as the cell renders it', () => {
    const entries = [entry('a.txt'), entry('longer-name.md')]
    // Split layout: the cell shows the name without its extension.
    expect(measureFullListNameWidth({ entries, showExtensionInName: false, showTags: false })).toBe(11 * 7 + 2)
    expect(measureFullListNameWidth({ entries, showExtensionInName: true, showTags: false })).toBe(14 * 7 + 2)
  })

  it('adds the glyphs that ride after a name', () => {
    const entries = [entry('abc', { inColdStorage: true })]
    expect(
      measureFullListNameWidth({ entries, showExtensionInName: true, showTags: false, isRestricted: () => true }),
    ).toBe(3 * 7 + 14 + 14 + 2)
  })

  it('counts the `..` row and answers 0 with nothing to measure', () => {
    expect(measureFullListNameWidth({ entries: [], showExtensionInName: true, showTags: false })).toBe(0)
    expect(
      measureFullListNameWidth({ entries: [], showExtensionInName: true, showTags: false, includeParentRow: true }),
    ).toBe(2 * 7 + 2)
    _setMeasureForTests(null)
  })
})
