/**
 * The text pane's data, shared by both layouts so a layout switch refetches nothing: each side's
 * line store and the one segment store. The visible layout reports which rows of each side it
 * draws (`setWindows`), and the pane's effect (`runWindowEffect`) fetches around them.
 */
import type { CompareLayout } from '#lib/tauri-commands/index.js'
import { createCompareLines } from './compare-lines.svelte'
import { createCompareSegments } from './compare-segments.svelte'

/** Rows of one side a layout draws, `[from, to)`. */
export interface RowWindow {
  from: number
  to: number
}

export function createCompareData(deps: { getSessionId: () => string; getLayout: () => CompareLayout }) {
  let windows = $state<{ left: RowWindow; right: RowWindow }>({ left: { from: 0, to: 0 }, right: { from: 0, to: 0 } })
  /** One window of prefetch each way, so a scroll rarely meets an empty row. */
  const margin = (window: RowWindow) => Math.max(20, window.to - window.from)

  const left = createCompareLines({
    side: 'left',
    getSessionId: deps.getSessionId,
    getTotalRows: () => deps.getLayout().leftRows,
    getWantedFrom: () => windows.left.from - margin(windows.left),
    getWantedTo: () => windows.left.to + margin(windows.left),
  })
  const right = createCompareLines({
    side: 'right',
    getSessionId: deps.getSessionId,
    getTotalRows: () => deps.getLayout().rightRows,
    getWantedFrom: () => windows.right.from - margin(windows.right),
    getWantedTo: () => windows.right.to + margin(windows.right),
  })
  const segments = createCompareSegments({
    getSessionId: deps.getSessionId,
    getAlignedRows: () => deps.getLayout().alignedRows,
  })

  return {
    left,
    right,
    segments,
    lines(side: 'left' | 'right') {
      return side === 'left' ? left : right
    },
    /** What the visible layout draws now; the pane's effect fetches around it. */
    setWindows(next: { left: RowWindow; right: RowWindow }): void {
      const same =
        next.left.from === windows.left.from &&
        next.left.to === windows.left.to &&
        next.right.from === windows.right.from &&
        next.right.to === windows.right.to
      if (!same) windows = next
    },
    /** The pane's effect body. */
    runWindowEffect(): void {
      left.runWindowEffect()
      right.runWindowEffect()
    },
    /** Every cached line and segment means something else after a re-layout. */
    reset(): void {
      segments.reset()
      left.reset()
      right.reset()
    },
    get failed(): boolean {
      return left.failed || right.failed || segments.failed
    },
    retry(): void {
      segments.retry()
      left.retry()
      right.retry()
    },
  }
}

export type CompareData = ReturnType<typeof createCompareData>
