/**
 * Keeping the reading position across a re-layout (an ignore toggle, a fold expansion), by LINE
 * number: a new layout renumbers the rows, so the old top row index would show unrelated text.
 * Before the change, `readingAnchorAt` names the left line at the top (from the cached rows);
 * after it, `findRowOfLine` finds the row showing that line in the new layout by probing rows
 * near the old index (`compare_get_lines`), galloping out and then bisecting, so it's bounded
 * (about 2 log₂ n probes) however far the line moved. Pure apart from the probe it's given.
 */
import type { CompareLine } from '#lib/tauri-commands/index.js'

/** How far back a continuation row walks to the row that starts its line. */
const CONTINUATION_WALK = 50

/** A cap on probes, past which the caller keeps the old row index. */
const MAX_PROBES = 64

/** The 1-based left lines one row shows: one for a line's first row, a fold's hidden run for a fold row. */
export interface RowLines {
  row: number
  first: number
  last: number
}

export function linesOfRow(row: number, line: CompareLine): RowLines | null {
  if (line.fold) return { row, first: line.fold.foldId + 1, last: line.fold.foldId + line.fold.hiddenLines }
  return line.lineNumber === null ? null : { row, first: line.lineNumber, last: line.lineNumber }
}

/**
 * The line at row `row` and the row its display starts on: a continuation walks back to its
 * line's first row, a fold names its first hidden line. `null` when the rows aren't cached.
 */
export function readingAnchorAt(
  row: number,
  rowAt: (row: number) => CompareLine | undefined,
): { line: number; row: number } | null {
  for (let index = row; index >= Math.max(0, row - CONTINUATION_WALK); index--) {
    const at = rowAt(index)
    if (!at) return null
    const lines = linesOfRow(index, at)
    if (lines) return { line: lines.first, row: index }
  }
  return null
}

/** Whether everything shown from a row on lies before the line; `null` once the probe cap is spent. */
type Before = (row: number) => Promise<boolean | null>

/**
 * The row showing 1-based `line`, searched outward from `near`. `probe(row)` answers the first
 * row at or after `row` that starts a line or is a fold, with the lines it shows (`null` past the
 * end). `null` when the line isn't found within the probe cap.
 */
export async function findRowOfLine({
  line,
  near,
  totalRows,
  probe,
}: {
  line: number
  near: number
  totalRows: number
  probe: (row: number) => Promise<RowLines | null>
}): Promise<RowLines | null> {
  if (totalRows <= 0) return null
  const answers = new Map<number, RowLines | null>()
  let probes = 0
  const before: Before = async (row) => {
    if (!answers.has(row)) {
      if (++probes > MAX_PROBES) return null
      answers.set(row, await probe(row))
    }
    const lines = answers.get(row)
    return lines != null && lines.last < line
  }
  const start = Math.max(0, Math.min(totalRows - 1, Math.floor(near)))
  const bracket = await gallop(before, start, totalRows)
  const hi = bracket && (await bisect(before, bracket))
  if (hi == null || hi >= totalRows) return null
  const found = answers.get(hi) ?? (await probe(hi))
  return found !== null && found.first <= line && line <= found.last ? found : null
}

/**
 * Gallops away from `start` (1, 2, 4, … rows) until `before` flips or the rows end: `lo` lies
 * before the line (or is -1), `hi` doesn't (or is the end).
 */
async function gallop(before: Before, start: number, totalRows: number): Promise<{ lo: number; hi: number } | null> {
  const startBefore = await before(start)
  if (startBefore === null) return null
  let last = start
  for (let step = 1; ; step *= 2) {
    const row = startBefore ? start + step : start - step
    if (row < 0 || row >= totalRows) return startBefore ? { lo: last, hi: totalRows } : { lo: -1, hi: last }
    const isBefore = await before(row)
    if (isBefore === null) return null
    if (isBefore !== startBefore) return startBefore ? { lo: last, hi: row } : { lo: row, hi: last }
    last = row
  }
}

/** Narrows a bracket to the first row not before the line; `null` once the probe cap is spent. */
async function bisect(before: Before, bracket: { lo: number; hi: number }): Promise<number | null> {
  let { lo, hi } = bracket
  while (hi - lo > 1) {
    const mid = (lo + hi) >> 1
    const isBefore = await before(mid)
    if (isBefore === null) return null
    if (isBefore) lo = mid
    else hi = mid
  }
  return hi
}
