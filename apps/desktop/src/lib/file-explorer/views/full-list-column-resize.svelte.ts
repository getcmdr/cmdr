/**
 * Drag-to-resize for Full view's column borders (#804). A press on a header
 * border's handle starts a session; the pointer's travel past a small threshold
 * resizes the column to the border's LEFT, one write per animation frame, into a
 * local `override` the view renders from. Release commits once through
 * `commit` (the tab state and its save), so a drag never writes per frame.
 * A drag from auto starts from the rendered layout (`seedManualWidths`), so
 * nothing jumps when the tab turns manual.
 *
 * All widths here are RENDERED px (at the effective text scale); the view
 * converts to and from the stored scale-1 values.
 */

import {
  dragColumnWidth,
  seedManualWidths,
  withColumnWidth,
  type AutoColumnWidths,
  type ColumnLayout,
  type ManualColumnWidths,
  type ResizableColumn,
} from './full-list-column-widths'
import type { ColumnMinWidths } from './measure-column-widths'

export interface ColumnResizeDeps {
  /** The layout on screen right now. */
  layout: () => ColumnLayout
  /** The manual widths at the rendered scale, or `undefined` while the tab is in auto. */
  manual: () => ManualColumnWidths | undefined
  auto: () => AutoColumnWidths
  minWidths: () => ColumnMinWidths
  /** The width a double-click fits `column` to (the visible rows' content). */
  fitWidth: (column: ResizableColumn) => number
  /** Makes `widths` the tab's manual layout (rendered px). */
  commit: (widths: ManualColumnWidths) => void
  /** Overridable for tests. */
  requestFrame?: (callback: () => void) => number
  cancelFrame?: (handle: number) => void
}

export interface ColumnResize {
  /** The widths a drag in progress shows, ahead of the commit; `null` otherwise. */
  readonly override: ManualColumnWidths | null
  /** The column being dragged, or `null`. */
  readonly dragging: ResizableColumn | null
  /** The handle's `pointerdown`. */
  start: (column: ResizableColumn, event: PointerEvent) => void
  /** The handle's `dblclick`: fit `column` to its content, staying manual. */
  fit: (column: ResizableColumn) => void
  /** The manual layout the screen shows now (auto seeds one), for the toggle to leave auto with. */
  currentWidths: () => ManualColumnWidths
}

export function createColumnResize(deps: ColumnResizeDeps): ColumnResize {
  const requestFrame = deps.requestFrame ?? ((cb: () => void) => requestAnimationFrame(cb))
  const cancelFrame =
    deps.cancelFrame ??
    ((handle: number) => {
      cancelAnimationFrame(handle)
    })
  let override = $state<ManualColumnWidths | null>(null)
  let dragging = $state<ResizableColumn | null>(null)

  function currentWidths(): ManualColumnWidths {
    return deps.manual() ?? seedManualWidths(deps.layout(), deps.auto())
  }

  function renderedWidth(column: ResizableColumn): number {
    return deps.layout().tracks.find((t) => t.column === column)?.width ?? 0
  }

  function start(column: ResizableColumn, event: PointerEvent): void {
    if (event.button !== 0) return
    // The handle owns this press: no sort click, no text selection, no pane drag.
    event.preventDefault()
    event.stopPropagation()
    const target = event.currentTarget instanceof Element ? event.currentTarget : null
    try {
      target?.setPointerCapture(event.pointerId)
    } catch {
      // A pointer the browser doesn't track (a synthetic event) can't be captured. The window
      // listeners below follow the drag either way; capture only keeps it past the webview's edge.
    }
    const base = currentWidths()
    const startWidth = renderedWidth(column)
    const startX = event.clientX
    const min = deps.minWidths()[column]
    let pending: number | null = null
    let latest: ManualColumnWidths | null = null
    dragging = column

    const onMove = (e: PointerEvent): void => {
      const width = dragColumnWidth({ startWidth, startX, x: e.clientX, min })
      if (width === null && latest === null) return
      latest = withColumnWidth(base, column, width ?? startWidth, min)
      if (pending === null) {
        pending = requestFrame(() => {
          pending = null
          override = latest
        })
      }
    }
    const finish = (commitIt: boolean): void => {
      window.removeEventListener('pointermove', onMove)
      window.removeEventListener('pointerup', onUp)
      window.removeEventListener('pointercancel', onCancel)
      window.removeEventListener('keydown', onKey, true)
      if (pending !== null) cancelFrame(pending)
      if (target?.hasPointerCapture(event.pointerId) === true) target.releasePointerCapture(event.pointerId)
      if (commitIt && latest !== null) deps.commit(latest)
      override = null
      dragging = null
    }
    const onUp = (): void => {
      finish(true)
    }
    const onCancel = (): void => {
      finish(false)
    }
    // Escape mid-drag puts the column back.
    const onKey = (e: KeyboardEvent): void => {
      if (e.key !== 'Escape') return
      e.preventDefault()
      e.stopPropagation()
      finish(false)
    }
    window.addEventListener('pointermove', onMove)
    window.addEventListener('pointerup', onUp)
    window.addEventListener('pointercancel', onCancel)
    window.addEventListener('keydown', onKey, true)
  }

  function fit(column: ResizableColumn): void {
    const target = deps.fitWidth(column)
    if (target <= 0) return
    deps.commit(withColumnWidth(currentWidths(), column, target, deps.minWidths()[column]))
  }

  return {
    get override() {
      return override
    },
    get dragging() {
      return dragging
    },
    start,
    fit,
    currentWidths,
  }
}
