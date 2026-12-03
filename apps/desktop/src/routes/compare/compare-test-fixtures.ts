/** Builders for the compare tests' lines, segments, layouts, and open results, plus a fake session over them. */
import type {
  CompareAxis,
  CompareChangeTarget,
  CompareLayout,
  CompareLine,
  CompareOpenResult,
  CompareSegment,
  CompareSegmentKind,
  CompareSide,
} from '#lib/tauri-commands/index.js'

export function line(text: string, lineNumber: number | null, extra: Partial<CompareLine> = {}): CompareLine {
  return { kind: 'equal', lineNumber, text, inline: [], continues: false, eol: 'lf', fold: null, ...extra }
}

export function layoutOf(overrides: Partial<CompareLayout> = {}): CompareLayout {
  return {
    leftRows: 10,
    rightRows: 10,
    alignedRows: 10,
    identical: false,
    changes: 2,
    insertedLines: 3,
    deletedLines: 1,
    modifiedLines: 2,
    rulerLeft: [null, 'inserted', null, 'deleted', 'modified'],
    rulerRight: [null, 'inserted', null, 'deleted', 'modified'],
    rulerAligned: [null, 'inserted', null, 'deleted', 'modified'],
    ...overrides,
  }
}

export function openResultOf(layout: CompareLayout | null = layoutOf()): CompareOpenResult {
  return {
    sessionId: 'session_1',
    kind: 'text',
    left: { fileName: 'left_file.txt', totalBytes: 100, encoding: 'utf8' },
    right: { fileName: 'right_file.txt', totalBytes: 120, encoding: 'windows1252' },
    layout,
    bytes: null,
  }
}

/** One block of a fake diff: `left` rows on the left and `right` on the right (a fold is 1 and 1). */
export interface BlockSpec {
  kind: CompareSegmentKind
  left: number
  right: number
  /** For a fold: the lines it hides. */
  hidden?: number
  /** Another segment of the change block before it (a modified block's pair or gap segment): same number. */
  continues?: boolean
}

/**
 * A whole fake diff built from blocks: its segments (with every axis's ranges and change numbers),
 * each side's lines, and the layout. Lines read `<side> <line number>`; a modified line marks its
 * first word as changed.
 */
export function fakeDiff(blocks: readonly BlockSpec[]) {
  const segments: CompareSegment[] = []
  const lines: Record<CompareSide, CompareLine[]> = { left: [], right: [] }
  const lineNumber = { left: 1, right: 1 }
  let aligned = 0
  let change = 0
  for (const block of blocks) {
    const isChange = block.kind === 'modified' || block.kind === 'inserted' || block.kind === 'deleted'
    if (isChange && block.continues !== true) change++
    // A fold's id is the first left line it hides, 0-based, as Rust names it.
    const fold = block.kind === 'fold' ? { foldId: lineNumber.left - 1, hiddenLines: block.hidden ?? 10 } : null
    const ranges = { left: { start: 0, end: 0 }, right: { start: 0, end: 0 } }
    for (const side of ['left', 'right'] as const) {
      const count = block[side]
      ranges[side] = { start: lines[side].length, end: lines[side].length + count }
      for (let i = 0; i < count; i++) {
        if (fold) {
          lines[side].push(line('', null, { kind: 'fold', fold, eol: null }))
          lineNumber[side] += fold.hiddenLines
        } else {
          const text = `${side} ${String(lineNumber[side])}`
          const inline = block.kind === 'modified' ? [{ start: 0, len: side.length }] : []
          lines[side].push(line(text, lineNumber[side]++, { kind: block.kind, inline }))
        }
      }
    }
    const span = block.kind === 'fold' ? 1 : Math.max(block.left, block.right)
    segments.push({
      kind: block.kind,
      left: ranges.left,
      right: ranges.right,
      aligned: { start: aligned, end: aligned + span },
      change: isChange ? change : null,
      fold,
    })
    aligned += span
  }
  const layout = layoutOf({
    leftRows: lines.left.length,
    rightRows: lines.right.length,
    alignedRows: aligned,
    changes: change,
    identical: change === 0,
  })
  return { segments, lines, layout }
}

export type FakeDiff = ReturnType<typeof fakeDiff>

/** `compare_get_lines` over a fake diff, answering in full. */
export function answerLines(diff: FakeDiff, side: CompareSide, fromRow: number, count: number) {
  return Promise.resolve({ side, firstRow: fromRow, rows: diff.lines[side].slice(fromRow, fromRow + count) })
}

/** `compare_get_segments` over a fake diff: the overlapping segments plus one either side. */
export function answerSegments(diff: FakeDiff, axis: CompareAxis, fromRow: number, toRow: number) {
  const overlapping = diff.segments
    .map((segment, index) => ({ segment, index }))
    .filter(({ segment }) => {
      const range = segment[axis]
      return range.start < toRow && (range.end > fromRow || (range.start === range.end && range.start >= fromRow))
    })
  if (overlapping.length === 0) return Promise.resolve({ axis, segments: [] })
  const first = Math.max(0, overlapping[0].index - 1)
  const last = Math.min(diff.segments.length - 1, overlapping[overlapping.length - 1].index + 1)
  return Promise.resolve({ axis, segments: diff.segments.slice(first, last + 1) })
}

/** `compare_find_change` over a fake diff. */
export function answerFindChange(
  diff: FakeDiff,
  axis: CompareAxis,
  fromRow: number,
  forward: boolean,
): Promise<CompareChangeTarget | null> {
  // A block's first segment stands for it.
  const changes = diff.segments.filter(
    (segment, index) => segment.change !== null && diff.segments[index - 1]?.change !== segment.change,
  )
  const pick = forward
    ? changes.find((segment) => segment[axis].start > fromRow)
    : [...changes].reverse().find((segment) => segment[axis].start < fromRow)
  if (!pick || pick.change === null) return Promise.resolve(null)
  return Promise.resolve({
    change: pick.change,
    leftRow: pick.left.start,
    rightRow: pick.right.start,
    alignedRow: pick.aligned.start,
  })
}
