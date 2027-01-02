/**
 * The order a finished live search leaves its rows in.
 *
 * The rules mirror the backend's (`ranking::stem_for` / `classify_match`), and the
 * mirror is the point: if the two disagree about which row leads, the same query looks
 * different depending on whether the drive happened to be indexed — which is the whole
 * thing this effort exists to remove.
 */

import { describe, it, expect } from 'vitest'
import type { SearchResultEntry } from '#lib/tauri-commands/index.js'
import cases from '../../../../../crates/cmdr-search/src/words_cases.json'
import { rankLiveResults } from './live-ranking'

function entry(name: string, modifiedAt: number | null = 1_700_000_000): SearchResultEntry {
  return {
    name,
    path: `/Users/test/${name}`,
    parentPath: '/Users/test',
    isDirectory: false,
    size: 10,
    modifiedAt,
    iconId: 'ext:txt',
    shownSize: { logical: null, physical: null, smart: null, onDiskDiffers: false },
  }
}

const names = (entries: SearchResultEntry[]): string[] => entries.map((e) => e.name)

describe('the bands shared with the index', () => {
  const inOrder = (names: string[], options: Parameters<typeof rankLiveResults>[1]) => {
    // Oldest first, so an order that comes out right can't be recency's doing.
    const rows = names.map((name, index) => entry(name, index + 1))
    return rankLiveResults(rows, options).map((row) => row.name)
  }

  it.each(cases.bands)('$text', ({ text, exact, prefix, phrase, allWords, someWords }) => {
    const bands = [exact, prefix, phrase, allWords, someWords]
    const options = { query: text, mode: 'filename' as const, caseSensitive: false }
    expect(inOrder(bands.flat(), options)).toEqual(bands.flatMap((names) => [...names].reverse()))
  })

  it.each(cases.wholePath)('puts the item whose whole path was typed first: $text', ({ text, first, others }) => {
    // Oldest first, so the item itself can't lead on its date.
    const rows = [first, ...others].map((path, index) => {
      const cut = path.lastIndexOf('/')
      const parentPath = path.slice(0, cut).replace(/^\/Users\/test_user(?=\/|$)/, '~') || '/'
      return { ...entry(path.slice(cut + 1), index + 1), path, parentPath }
    })
    expect(rankLiveResults(rows, { query: text, mode: 'filename', caseSensitive: false })[0].path).toBe(first)
  })

  it('has one band for a wildcard, a regex, or nothing typed', () => {
    for (const [query, mode] of [
      ['report*', 'filename'],
      ['re?ort', 'filename'],
      ['report', 'regex'],
      ['   ', 'filename'],
    ] as const) {
      expect(inOrder(['report', 'my report'], { query, mode, caseSensitive: false })).toEqual(['my report', 'report'])
    }
  })

  it("keeps the AI's text one piece, as the backend reads it", () => {
    const options = { query: 'app package', mode: 'ai' as const, caseSensitive: false }
    expect(inOrder(['app package', 'my app package'], options)).toEqual(['app package', 'my app package'])
  })

  it('reads a name in either normal form', () => {
    const options = { query: 'caf\u{e9}', mode: 'filename' as const, caseSensitive: false }
    expect(inOrder(['cafe\u{301}', 'my caf\u{e9}'], options)[0]).toBe('cafe\u{301}')
    expect(inOrder(['caf\u{e9}', 'my caf\u{e9}'], options)[0]).toBe('caf\u{e9}')
  })
})

describe('rankLiveResults', () => {
  const opts = { query: 'report', mode: 'filename' as const, caseSensitive: false }

  it('leads with the exact name, then the prefixes, then the rest', () => {
    const ranked = rankLiveResults([entry('quarterly-report.txt'), entry('report-draft.txt'), entry('report')], opts)
    expect(names(ranked)).toEqual(['report', 'report-draft.txt', 'quarterly-report.txt'])
  })

  it('orders newest first inside a band', () => {
    const ranked = rankLiveResults(
      [entry('report-a.txt', 100), entry('report-c.txt', 300), entry('report-b.txt', 200)],
      opts,
    )
    expect(names(ranked)).toEqual(['report-c.txt', 'report-b.txt', 'report-a.txt'])
  })

  it('does not let a row Cmdr cannot date lead on the strength of not knowing', () => {
    const ranked = rankLiveResults([entry('report-undated.txt', null), entry('report-old.txt', 1)], opts)
    expect(names(ranked)).toEqual(['report-old.txt', 'report-undated.txt'])
  })

  it('breaks a full tie by path, so the same set always renders the same way', () => {
    const ranked = rankLiveResults([entry('report-b.txt', 5), entry('report-a.txt', 5)], opts)
    expect(names(ranked)).toEqual(['report-a.txt', 'report-b.txt'])
  })

  it('honors case sensitivity when the user asked for it', () => {
    const insensitive = rankLiveResults([entry('older.txt', 9), entry('REPORT', 1)], opts)
    expect(names(insensitive)[0]).toBe('REPORT')

    const sensitive = rankLiveResults([entry('older.txt', 9), entry('REPORT', 1)], { ...opts, caseSensitive: true })
    expect(names(sensitive)[0]).toBe('older.txt')
  })

  it('falls back to pure recency when the pattern carries no gradient', () => {
    const ranked = rankLiveResults([entry('a.pdf', 1), entry('b.pdf', 3), entry('c.pdf', 2)], {
      query: '*.pdf',
      mode: 'filename',
      caseSensitive: false,
    })
    expect(names(ranked)).toEqual(['b.pdf', 'c.pdf', 'a.pdf'])
  })

  it('leaves the input array alone', () => {
    const input = [entry('quarterly-report.txt'), entry('report')]
    rankLiveResults(input, opts)
    expect(names(input)).toEqual(['quarterly-report.txt', 'report'])
  })
})
