/**
 * What both layouts measure off the rows they draw, per side: the number column's digits and the
 * widest line (for the horizontal scrollbar). Both only grow while a layout stands, so nothing
 * reflows back and forth while scrolling; a re-layout starts the widths over. Call during a
 * component's init: it owns an `$effect`.
 */
import { untrack } from 'svelte'
import type { CompareLayout, CompareLine, CompareSide } from '#lib/tauri-commands/index.js'
import { textColumns } from './compare-text'

/** The fewest digits a number column takes, so a short file's column doesn't look cramped. */
const MIN_DIGITS = 3

export function useLineMeasures(deps: {
  getLayout: () => CompareLayout
  /** The rows of `side` on screen, `[from, to)`. */
  getWindow: (side: CompareSide) => { from: number; to: number }
  getLine: (side: CompareSide, row: number) => CompareLine | undefined
}) {
  let digits = $state({ left: MIN_DIGITS, right: MIN_DIGITS })
  let widest = $state({ left: 0, right: 0 })
  let measuredLayout: CompareLayout | null = null

  $effect(() => {
    const layout = deps.getLayout()
    const next = untrack(() => ({ digits: { ...digits }, widest: { ...widest } }))
    if (layout !== measuredLayout) {
      measuredLayout = layout
      next.widest = { left: 0, right: 0 }
    }
    for (const side of ['left', 'right'] as const) {
      const rows = side === 'left' ? layout.leftRows : layout.rightRows
      next.digits[side] = Math.max(next.digits[side], String(rows).length)
      const { from, to } = deps.getWindow(side)
      for (let row = Math.max(0, from); row < Math.min(rows, to); row++) {
        const line = deps.getLine(side, row)
        if (!line) continue
        if (line.lineNumber !== null) next.digits[side] = Math.max(next.digits[side], String(line.lineNumber).length)
        next.widest[side] = Math.max(next.widest[side], textColumns(line.text))
      }
    }
    untrack(() => {
      if (next.digits.left !== digits.left || next.digits.right !== digits.right) digits = next.digits
      if (next.widest.left !== widest.left || next.widest.right !== widest.right) widest = next.widest
    })
  })

  return {
    get digits() {
      return digits
    },
    get widest() {
      return widest
    },
  }
}
