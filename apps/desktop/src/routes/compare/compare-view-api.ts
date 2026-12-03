/**
 * What the pane may call on either text layout through `bind:this`. In a `.ts` file, since the
 * typed lint can't resolve a type exported from a `.svelte` module into a call.
 */
import type { CompareAxis, CompareChangeTarget } from '#lib/tauri-commands/index.js'

export interface CompareViewApi {
  /** The axis change navigation runs on: the left side's rows (connected) or the aligned rows. */
  navAxis: () => CompareAxis
  /** The whole row on `navAxis()` at the top of the view. */
  topRow: () => number
  /** Scrolls so the change's start sits near the top (both sides, in the connected layout). */
  scrollToChange: (target: CompareChangeTarget) => void
  /** The left side's row at the top (fractional), so a layout switch or a re-layout keeps the reading position. */
  readingRow: () => number
  /** Scrolls so left row `row` (fractional) is at the top: `readingRow`'s inverse. */
  showReadingRow: (row: number) => void
  focus: () => void
  /** Whether change `change`'s block is at least partly on screen. */
  changeInView: (change: number) => boolean
}

/** How far below the top a change lands after a jump: a quarter of the view, so what led up to it shows too. */
export function changeLead(viewportRows: number): number {
  return Math.floor(viewportRows / 4)
}

/** What a layout calls on its `CompareScroller` through `bind:this`. */
export interface CompareScrollerApi {
  /** Moves to row `top` (fractional), clamped; reported as not the person's. Returns where it landed. */
  setTop: (top: number) => number
  focus: () => void
}

/** What a layout calls on a `CompareHbar` through `bind:this`. */
export interface CompareHbarApi {
  scrollBy: (delta: number) => void
}

/** A scroller's position report: `user` for the person's own scrolling. */
export interface ScrollPosition {
  top: number
  user: boolean
}

/** A sideways wheel or trackpad gesture over a scroller. */
export interface SidewaysGesture {
  clientX: number
  delta: number
}
