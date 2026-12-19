/**
 * Full view's per-tab column widths (issue #804): `auto`, the shrink-wrapped
 * layout (Name `1fr`, Ext / Size / date fitted to the rows on screen, the
 * narrow-pane fit dropping the date then Ext), or `manual`, Total Commander
 * style: every track a fixed width the user drags, the list scrolling sideways
 * when they sum wider than the pane, and Name taking any spare room.
 *
 * Pure, so the tab state, the view, and the tests share one answer. Widths are
 * STORED at text scale 1 and rendered at the effective scale, so a text-size
 * change keeps their proportions. `DETAILS.md` § "Resizable columns".
 */

import { ROW_INLINE_CHROME, TRACK_GAP } from './full-list-column-fit'

/** A track the user can resize, by the column to the LEFT of the border they drag. */
export type ResizableColumn = 'name' | 'git' | 'ext' | 'size' | 'date'

/** The resizable tracks left to right, after the icon. */
export const COLUMN_ORDER: readonly ResizableColumn[] = ['name', 'git', 'ext', 'size', 'date']

/** A manual layout's widths in px. `git` is absent until the user sizes the Git column. */
export interface ManualColumnWidths {
  name: number
  ext: number
  size: number
  date: number
  git?: number
}

/** One tab's Full-view column widths. Persisted with the tab (`tab-types.ts`). */
export type ColumnWidthsState = { mode: 'auto' } | { mode: 'manual'; widths: ManualColumnWidths }

/** A fresh auto state (a new object each call, so two tabs never share one `$state` proxy). */
export function autoColumnWidths(): ColumnWidthsState {
  return { mode: 'auto' }
}

/** No track grows past this; a stray drag to the screen edge stays recoverable. */
export const MAX_COLUMN_WIDTH = 4000

/** How far the pointer must travel on a border before a press counts as a drag. */
export const RESIZE_DRAG_THRESHOLD_PX = 3

const isWidth = (value: unknown): value is number =>
  typeof value === 'number' && Number.isFinite(value) && value > 0 && value <= MAX_COLUMN_WIDTH

/**
 * A persisted value read back as a state. Anything that isn't a well-formed
 * manual layout (an older tab without the field, a hand-edited file) is auto,
 * so a bad value can never cost the user their tabs.
 */
export function parseColumnWidthsState(raw: unknown): ColumnWidthsState {
  if (typeof raw !== 'object' || raw === null) return autoColumnWidths()
  const obj = raw as Record<string, unknown>
  if (obj.mode !== 'manual' || typeof obj.widths !== 'object' || obj.widths === null) return autoColumnWidths()
  const w = obj.widths as Record<string, unknown>
  if (!isWidth(w.name) || !isWidth(w.ext) || !isWidth(w.size) || !isWidth(w.date)) return autoColumnWidths()
  const widths: ManualColumnWidths = { name: w.name, ext: w.ext, size: w.size, date: w.date }
  if (isWidth(w.git)) widths.git = w.git
  return { mode: 'manual', widths }
}

/** A deep copy: a new tab inherits its parent's state without sharing the object. */
export function copyColumnWidthsState(state: ColumnWidthsState): ColumnWidthsState {
  return state.mode === 'auto' ? autoColumnWidths() : { mode: 'manual', widths: { ...state.widths } }
}

/** Every width times `factor`, to a tenth of a pixel (stored values stay short in the JSON). */
function scaleWidths(widths: ManualColumnWidths, factor: number): ManualColumnWidths {
  const at = (w: number): number => Math.round(w * factor * 10) / 10
  const scaled: ManualColumnWidths = {
    name: at(widths.name),
    ext: at(widths.ext),
    size: at(widths.size),
    date: at(widths.date),
  }
  if (widths.git !== undefined) scaled.git = at(widths.git)
  return scaled
}

/** Stored (scale 1) widths as rendered at `scale`. */
export function renderedWidths(stored: ManualColumnWidths, scale: number): ManualColumnWidths {
  return scaleWidths(stored, scale)
}

/** Rendered widths at `scale` as stored (scale 1). */
export function storedWidths(rendered: ManualColumnWidths, scale: number): ManualColumnWidths {
  return scaleWidths(rendered, scale > 0 ? 1 / scale : 1)
}

/** Which optional tracks the row has. Name is always there. */
export interface PresentColumns {
  git: boolean
  ext: boolean
  size: boolean
  date: boolean
}

/** The auto widths in hand: the measured Ext / Size / date plus the Git track's fixed width. */
export interface AutoColumnWidths {
  ext: number
  size: number
  date: number
  git: number
}

export interface ColumnTrack {
  column: ResizableColumn
  /** The px the track renders at (Name's resolved `1fr` included). */
  width: number
}

export interface ColumnLayout {
  /** The rows' and the header's `grid-template-columns`. */
  gridTemplate: string
  /** Every present track, left to right, with its rendered width. */
  tracks: ColumnTrack[]
  /**
   * Manual mode only: the row's minimum width (tracks, gaps, and inline chrome).
   * When it's wider than the pane, the list scrolls sideways.
   */
  contentWidth?: number
}

const px = (width: number): string => `${String(width)}px`

/**
 * The grid for one Full-view row. Auto keeps today's template (Name `1fr`); manual
 * gives every track its own width and Name `minmax(<name>px, 1fr)`, so Name takes
 * the spare room in a wide pane and the row overflows (scrolls) in a narrow one.
 */
export function layoutColumns(args: {
  /** The scroller's `clientWidth` (scrollbar excluded); 0 while unmeasured. */
  rowAreaWidth: number
  iconWidth: number
  present: PresentColumns
  auto: AutoColumnWidths
  /** The manual widths at the rendered scale, or `undefined` for auto. */
  manual?: ManualColumnWidths
}): ColumnLayout {
  const { rowAreaWidth, iconWidth, present, auto, manual } = args
  const widthOf = (column: Exclude<ResizableColumn, 'name'>): number => {
    if (manual === undefined) return auto[column]
    if (column === 'git') return manual.git ?? auto.git
    return manual[column]
  }
  const others = COLUMN_ORDER.filter((c): c is Exclude<ResizableColumn, 'name'> => c !== 'name' && present[c]).map(
    (column) => ({ column, width: widthOf(column) }),
  )
  // Every non-Name track costs its width plus one gap, the icon included.
  const fixed = iconWidth + TRACK_GAP + others.reduce((sum, t) => sum + t.width + TRACK_GAP, 0)
  const available = Math.max(0, rowAreaWidth - ROW_INLINE_CHROME - fixed)
  const nameWidth = manual === undefined ? available : Math.max(manual.name, available)
  const nameTrack = manual === undefined ? '1fr' : `minmax(${px(manual.name)}, 1fr)`
  return {
    gridTemplate: [px(iconWidth), nameTrack, ...others.map((t) => px(t.width))].join(' '),
    tracks: [{ column: 'name', width: nameWidth }, ...others],
    contentWidth: manual === undefined ? undefined : ROW_INLINE_CHROME + fixed + manual.name,
  }
}

export interface ColumnBorder {
  column: ResizableColumn
  /** The border's centre, in px from the row's (or header's) left border edge. */
  x: number
}

/**
 * Where each resize handle sits: the middle of the gap after its column (the
 * last one just past its right edge, in the row's end padding).
 */
export function columnBorders(layout: ColumnLayout, iconWidth: number): ColumnBorder[] {
  let x = ROW_INLINE_CHROME / 2 + iconWidth + TRACK_GAP
  return layout.tracks.map(({ column, width }) => {
    x += width + TRACK_GAP
    return { column, x: x - TRACK_GAP / 2 }
  })
}

/**
 * A manual layout seeded from what's on screen, so leaving auto moves nothing:
 * each rendered track's width, and the auto width for a track not drawn right
 * now (Ext under `showExtensionInName`, a date the narrow-pane fit dropped).
 */
export function seedManualWidths(layout: ColumnLayout, auto: AutoColumnWidths): ManualColumnWidths {
  const rendered = new Map(layout.tracks.map((t) => [t.column, t.width]))
  const widths: ManualColumnWidths = {
    name: Math.round(rendered.get('name') ?? 0),
    ext: Math.round(rendered.get('ext') ?? auto.ext),
    size: Math.round(rendered.get('size') ?? auto.size),
    date: Math.round(rendered.get('date') ?? auto.date),
  }
  const git = rendered.get('git')
  if (git !== undefined) widths.git = Math.round(git)
  return widths
}

/** Clamps a width into `[min, MAX_COLUMN_WIDTH]`, in whole px. */
export function clampColumnWidth(width: number, min: number): number {
  return Math.round(Math.min(MAX_COLUMN_WIDTH, Math.max(min, width)))
}

/** `widths` with `column` set to `width`, clamped to its minimum. */
export function withColumnWidth(
  widths: ManualColumnWidths,
  column: ResizableColumn,
  width: number,
  min: number,
): ManualColumnWidths {
  return { ...widths, [column]: clampColumnWidth(width, min) }
}

/** The width a drag asks for: the start width moved by the pointer's travel, or `null` under the threshold. */
export function dragColumnWidth(args: { startWidth: number; startX: number; x: number; min: number }): number | null {
  const travel = args.x - args.startX
  if (Math.abs(travel) < RESIZE_DRAG_THRESHOLD_PX) return null
  return clampColumnWidth(args.startWidth + travel, args.min)
}
