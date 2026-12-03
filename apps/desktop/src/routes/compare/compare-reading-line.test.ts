/** Keeping the reading position across a re-layout by line number: which line a row shows, and finding it again. */
import { describe, expect, it } from 'vitest'
import type { CompareLine } from '#lib/tauri-commands/index.js'
import { findRowOfLine, linesOfRow, readingAnchorAt, type RowLines } from './compare-reading-line'
import { line } from './compare-test-fixtures'

const fold = (foldId: number, hiddenLines: number): CompareLine =>
  line('', null, { kind: 'fold', fold: { foldId, hiddenLines }, eol: null })
const continuation = (text: string): CompareLine => line(text, null)

/** Lines 1–10, a fold hiding 11–50 (id 10), 51, a line 52 over three rows, 53–60. */
function rowsOfLayout(): CompareLine[] {
  const rows: CompareLine[] = []
  for (let n = 1; n <= 10; n++) rows.push(line(`l${String(n)}`, n))
  rows.push(fold(10, 40))
  rows.push(line('l51', 51))
  rows.push(line('l52a', 52, { continues: true }), continuation('l52b'), continuation('l52c'))
  for (let n = 53; n <= 60; n++) rows.push(line(`l${String(n)}`, n))
  return rows
}

/** `probe` over `rows`, counting calls: the first row at or after `row` that shows a line. */
function prober(rows: CompareLine[]) {
  let calls = 0
  return {
    get calls() {
      return calls
    },
    probe: (row: number): Promise<RowLines | null> => {
      calls++
      for (let index = row; index < rows.length; index++) {
        const lines = linesOfRow(index, rows[index])
        if (lines) return Promise.resolve(lines)
      }
      return Promise.resolve(null)
    },
  }
}

describe('linesOfRow', () => {
  it('names a line row’s own line, a fold’s hidden lines, and nothing for a continuation', () => {
    expect(linesOfRow(3, line('x', 4))).toEqual({ row: 3, first: 4, last: 4 })
    expect(linesOfRow(10, fold(10, 40))).toEqual({ row: 10, first: 11, last: 50 })
    expect(linesOfRow(13, continuation('y'))).toBeNull()
  })
})

describe('readingAnchorAt', () => {
  const rows = rowsOfLayout()
  const at = (row: number) => rows[row] as CompareLine | undefined

  it('anchors on the line a row shows, walking back from a continuation to its start', () => {
    expect(readingAnchorAt(4, at)).toEqual({ line: 5, row: 4 })
    expect(readingAnchorAt(14, at)).toEqual({ line: 52, row: 12 })
  })

  it('anchors a fold row on its first hidden line', () => {
    expect(readingAnchorAt(10, at)).toEqual({ line: 11, row: 10 })
  })

  it('has no anchor on a row that hasn’t arrived', () => {
    expect(readingAnchorAt(99, at)).toBeNull()
  })
})

describe('findRowOfLine', () => {
  const rows = rowsOfLayout()

  it('finds a line near where it was', async () => {
    const { probe } = prober(rows)
    expect(await findRowOfLine({ line: 53, near: 15, totalRows: rows.length, probe })).toEqual({
      row: 15,
      first: 53,
      last: 53,
    })
    expect(await findRowOfLine({ line: 5, near: 7, totalRows: rows.length, probe })).toMatchObject({ row: 4 })
  })

  it('finds a line that moved far either way, and a line inside a fold', async () => {
    const { probe } = prober(rows)
    expect(await findRowOfLine({ line: 60, near: 0, totalRows: rows.length, probe })).toMatchObject({ row: 22 })
    expect(await findRowOfLine({ line: 2, near: 22, totalRows: rows.length, probe })).toMatchObject({ row: 1 })
    expect(await findRowOfLine({ line: 30, near: 2, totalRows: rows.length, probe })).toEqual({
      row: 10,
      first: 11,
      last: 50,
    })
  })

  it('lands a continuation’s line on its first row', async () => {
    const { probe } = prober(rows)
    expect(await findRowOfLine({ line: 52, near: 14, totalRows: rows.length, probe })).toMatchObject({ row: 12 })
  })

  it('answers null for a line past the end, or with no rows', async () => {
    const { probe } = prober(rows)
    expect(await findRowOfLine({ line: 61, near: 5, totalRows: rows.length, probe })).toBeNull()
    expect(await findRowOfLine({ line: 1, near: 0, totalRows: 0, probe })).toBeNull()
  })

  it('stays bounded on a million rows', async () => {
    const total = 1_000_000
    let calls = 0
    const probe = (row: number): Promise<RowLines | null> => {
      calls++
      return Promise.resolve(row < total ? { row, first: row + 1, last: row + 1 } : null)
    }
    expect(await findRowOfLine({ line: 987_654, near: 3, totalRows: total, probe })).toMatchObject({ row: 987_653 })
    expect(calls).toBeLessThanOrEqual(45)
  })
})
