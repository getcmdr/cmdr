/**
 * Full view's column grid for one mounted list (#804): which widths render (the
 * tab's manual tracks, a drag's in-flight ones, or auto's shrink-wrap), the grid
 * template, the header's resize handles, and the "Auto set column widths"
 * switch. `FullList` hands in its live inputs as getters and renders what comes
 * back; the math is `full-list-column-widths.ts`, the drag
 * `full-list-column-resize.svelte.ts`.
 */

import {
  autoColumnWidths,
  columnBorders,
  layoutColumns,
  renderedWidths,
  storedWidths,
  type AutoColumnWidths,
  type ColumnLayout,
  type ColumnWidthsState,
  type ManualColumnWidths,
  type PresentColumns,
  type ResizableColumn,
} from './full-list-column-widths'
import { createColumnResize, type ColumnResize } from './full-list-column-resize.svelte'
import type { ColumnMinWidths } from './measure-column-widths'
import type { ColumnResizeHandle } from './FullListHeader.svelte'

export interface FullListColumnsDeps {
  /** The tab's state (stored at scale 1); `undefined` is auto. */
  state: () => ColumnWidthsState | undefined
  /** Makes `next` the tab's state. Absent: the widths aren't the user's (search results), no handles. */
  onChange: () => ((next: ColumnWidthsState) => void) | undefined
  /** The effective text scale. */
  scale: () => number
  /** The scroller's `clientWidth`. */
  rowAreaWidth: () => number
  iconWidth: () => number
  /** The tracks the row has. Reads `isManual` (manual never drops a column), so pass a getter. */
  present: () => PresentColumns
  /** The measured auto widths plus the Git track's. */
  auto: () => AutoColumnWidths
  minWidths: () => ColumnMinWidths
  /** The widest visible Name (a Name border double-click). */
  fitName: () => number
}

export interface FullListColumns {
  /** Whether the user may drag the borders. */
  readonly resizable: boolean
  /** Whether manual widths render (the tab's, or a drag's from auto). */
  readonly isManual: boolean
  readonly layout: ColumnLayout
  /** The header's handles, or `undefined` where the widths aren't the user's. */
  readonly resizeHandles: ColumnResizeHandle[] | undefined
  readonly resize: ColumnResize
  /** "Auto set column widths": `true` back to auto, `false` manual from what's on screen. */
  setAuto: (auto: boolean) => void
}

export function createFullListColumns(deps: FullListColumnsDeps): FullListColumns {
  const resizable = $derived(deps.onChange() !== undefined)
  const state = $derived(deps.state())
  const committed = $derived(
    resizable && state?.mode === 'manual' ? renderedWidths(state.widths, deps.scale()) : undefined,
  )

  const commit = (widths: ManualColumnWidths): void => {
    deps.onChange()?.({ mode: 'manual', widths: storedWidths(widths, deps.scale()) })
  }

  const resize = createColumnResize({
    layout: () => layout,
    manual: () => committed,
    auto: deps.auto,
    minWidths: deps.minWidths,
    fitWidth: (column: ResizableColumn) => (column === 'name' ? deps.fitName() : deps.auto()[column]),
    commit,
  })

  const manual = $derived(resize.override ?? committed)
  const layout = $derived(
    layoutColumns({
      rowAreaWidth: deps.rowAreaWidth(),
      iconWidth: deps.iconWidth(),
      present: deps.present(),
      auto: deps.auto(),
      manual,
    }),
  )
  const resizeHandles = $derived.by((): ColumnResizeHandle[] | undefined => {
    if (!resizable) return undefined
    const min = deps.minWidths()
    const widths: Partial<Record<ResizableColumn, number>> = Object.fromEntries(
      layout.tracks.map((t) => [t.column, t.width]),
    )
    return columnBorders(layout, deps.iconWidth()).map(({ column, x }) => ({
      column,
      x,
      width: widths[column] ?? 0,
      min: min[column],
    }))
  })

  function setAuto(auto: boolean): void {
    const isAuto = manual === undefined
    if (!resizable || auto === isAuto) return
    if (auto) deps.onChange()?.(autoColumnWidths())
    else commit(resize.currentWidths())
  }

  return {
    get resizable() {
      return resizable
    },
    get isManual() {
      return manual !== undefined
    },
    get layout() {
      return layout
    },
    get resizeHandles() {
      return resizeHandles
    },
    resize,
    setAuto,
  }
}
