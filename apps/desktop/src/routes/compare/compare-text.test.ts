import { describe, expect, it } from 'vitest'
import type { CompareLine } from '#lib/tauri-commands/index.js'
import { differsOnlyByEol, encodingLabel, lineNumberAt, rulerTicks, textColumns } from './compare-text'
import { line } from './compare-test-fixtures'

describe('rulerTicks', () => {
  it('ticks every bucket that holds a change, at its share of the track', () => {
    expect(rulerTicks([null, 'modified', 'equal', 'inserted'])).toEqual([
      { kind: 'modified', index: 1, top: 0.25, height: 0.25 },
      { kind: 'inserted', index: 3, top: 0.75, height: 0.25 },
    ])
    expect(rulerTicks([])).toEqual([])
  })
})

describe('line facts', () => {
  it('knows a modified line that differs only by its line ending', () => {
    expect(differsOnlyByEol(line('x', 3, { kind: 'modified', eol: 'crLf' }))).toBe(true)
    expect(differsOnlyByEol(line('x', 3, { kind: 'modified', inline: [{ start: 0, len: 1 }] }))).toBe(false)
    expect(differsOnlyByEol(line('x', 3, { kind: 'equal', eol: 'crLf' }))).toBe(false)
    expect(differsOnlyByEol(line('x', 3, { kind: 'modified', eol: null }))).toBe(false)
  })

  it('names the line a row belongs to, walking back over continuation rows', () => {
    const rows: CompareLine[] = [
      line('a', 7),
      line('b', 8, { continues: true }),
      line('c', null, { continues: true }),
      line('d', null),
    ]
    const at = (row: number) => rows[row]
    expect(lineNumberAt(0, at, 10)).toBe(7)
    expect(lineNumberAt(3, at, 10)).toBe(8)
    expect(lineNumberAt(3, at, 1)).toBeNull()
    expect(lineNumberAt(9, at, 10)).toBeNull()
  })

  it('says nothing for a fold row', () => {
    const fold = line('', null, { kind: 'fold', fold: { foldId: 1, hiddenLines: 9 } })
    expect(lineNumberAt(0, () => fold, 10)).toBeNull()
  })
})

describe('columns', () => {
  it('counts a tab to the next tab stop and a wide character as two columns', () => {
    expect(textColumns('abc')).toBe(3)
    expect(textColumns('\tx')).toBe(5)
    expect(textColumns('ab\tx')).toBe(5)
    expect(textColumns('abcd\tx')).toBe(9)
    expect(textColumns('漢字')).toBe(4)
    expect(textColumns('ｱＡ')).toBe(3)
    expect(textColumns('한\t!')).toBe(5)
    // A pair outside the BMP is one character: two columns for a wide one, one for the rest.
    expect(textColumns('𠀀')).toBe(2)
    expect(textColumns('𝔸')).toBe(1)
    expect(textColumns('')).toBe(0)
  })

  it('labels encodings with their technical names', () => {
    expect(encodingLabel('utf8')).toBe('UTF-8')
    expect(encodingLabel('windows1252')).toBe('Windows-1252')
  })
})
