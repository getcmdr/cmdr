/**
 * Pure helpers for the text diff views: row geometry, the scrollbar markers' math, line facts, and
 * column measuring. No Svelte, no IPC, so each is unit-tested on its own.
 */
import type { FileEncoding } from '#lib/ipc/bindings.js'
import type { CompareLine, CompareSegmentKind } from '#lib/tauri-commands/index.js'
import { getEffectiveScale } from '#lib/text-size.svelte.js'

/** The text row height at scale 1, in CSS pixels; the `.compare-row` rule's `calc(18px * var(--font-scale))` pairs with it. */
const COMPARE_ROW_HEIGHT_BASE = 18

/** The row height in CSS pixels at the current text scale. Read inside `$derived` to track a scale change. */
export function compareRowHeight(): number {
  return COMPARE_ROW_HEIGHT_BASE * getEffectiveScale()
}

/** Height of a view's horizontal scrollbar strip under its rows, in CSS pixels. */
export const COMPARE_HBAR_HEIGHT = 12

/** Rows drawn beyond each edge of a viewport, so a fast scroll doesn't flash empty. */
export const COMPARE_RENDER_MARGIN = 4

/** Technical names, not prose: the same in every language. */
const ENCODING_LABELS: Record<FileEncoding, string> = {
  utf8: 'UTF-8',
  utf8WithBom: 'UTF-8 with BOM',
  windows1252: 'Windows-1252',
  iso8859_1: 'ISO-8859-1',
  macRoman: 'Mac Roman',
  usAscii: 'US-ASCII',
  utf16Le: 'UTF-16 LE',
  utf16Be: 'UTF-16 BE',
}

export function encodingLabel(encoding: FileEncoding): string {
  return ENCODING_LABELS[encoding]
}

/** A scrollbar marker: where the bucket's tick sits and how tall it is, both as fractions of the track. */
export interface RulerTick {
  kind: Extract<CompareSegmentKind, 'modified' | 'inserted' | 'deleted'>
  index: number
  top: number
  height: number
}

/** The ticks of a 512-bucket ruler: one per bucket that holds a change. */
export function rulerTicks(ruler: readonly (CompareSegmentKind | null)[]): RulerTick[] {
  const count = ruler.length
  const ticks: RulerTick[] = []
  ruler.forEach((kind, index) => {
    if (kind === 'modified' || kind === 'inserted' || kind === 'deleted') {
      ticks.push({ kind, index, top: index / count, height: 1 / count })
    }
  })
  return ticks
}

/** The tick under a press at `at` (a fraction of the track), reaching `slack` past a thin tick's edges. */
export function tickAt(ticks: readonly RulerTick[], at: number, slack: number): RulerTick | undefined {
  return ticks.find((tick) => at >= tick.top - slack && at < tick.top + tick.height + slack)
}

/**
 * Whether a modified line differs from its partner in nothing but its line ending: Rust leaves
 * `inline` empty exactly then (an unpaired or otherwise changed line carries a range), so the row
 * shows its ending as a tag.
 */
export function differsOnlyByEol(line: CompareLine): boolean {
  return line.kind === 'modified' && line.inline.length === 0 && line.eol !== null
}

/**
 * The 1-based line row `row` belongs to: its own number, or for a continuation row the number of
 * the row that starts its line, walking back at most `limit` rows. `null` when none is in reach
 * (the rows weren't fetched, or it's a fold).
 */
export function lineNumberAt(
  row: number,
  rowAt: (row: number) => CompareLine | undefined,
  limit: number,
): number | null {
  for (let index = row; index >= Math.max(0, row - limit); index--) {
    const line = rowAt(index)
    if (!line || line.kind === 'fold') return null
    if (line.lineNumber !== null) return line.lineNumber
  }
  return null
}

/** The cells' tab stop, in columns; the `.text` rule's (`CompareLineCell.svelte`) `tab-size` pairs with it. */
export const COMPARE_TAB_SIZE = 4

/**
 * East Asian Wide and Fullwidth code points (the blocks that matter for text), which a
 * monospace font draws two columns wide. Sorted `[first, last]` pairs.
 */
const WIDE_RANGES: readonly (readonly [number, number])[] = [
  [0x1100, 0x115f],
  [0x2e80, 0x303e],
  [0x3041, 0x33ff],
  [0x3400, 0x4dbf],
  [0x4e00, 0x9fff],
  [0xa000, 0xa4cf],
  [0xa960, 0xa97f],
  [0xac00, 0xd7a3],
  [0xf900, 0xfaff],
  [0xfe10, 0xfe19],
  [0xfe30, 0xfe6f],
  [0xff00, 0xff60],
  [0xffe0, 0xffe6],
  [0x1f300, 0x1f64f],
  [0x1f900, 0x1f9ff],
  [0x20000, 0x2fffd],
  [0x30000, 0x3fffd],
]

function isWide(codePoint: number): boolean {
  for (const [first, last] of WIDE_RANGES) {
    if (codePoint < first) return false
    if (codePoint <= last) return true
  }
  return false
}

/**
 * How many columns `text` takes in a `white-space: pre` cell: a tab runs to the next stop, a
 * wide character takes two, everything else one (a surrogate pair is one character). Cheap
 * on plain text: below U+1100 there is nothing to look up.
 */
export function textColumns(text: string, tabSize: number = COMPARE_TAB_SIZE): number {
  let columns = 0
  for (let i = 0; i < text.length; i++) {
    const unit = text.charCodeAt(i)
    if (unit === 0x09) {
      columns += tabSize - (columns % tabSize)
      continue
    }
    if (unit < 0x1100) {
      columns++
      continue
    }
    const codePoint = text.codePointAt(i) ?? unit
    if (codePoint > 0xffff) i++
    columns += isWide(codePoint) ? 2 : 1
  }
  return columns
}
