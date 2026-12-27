/**
 * Full view's per-tab column widths (issue #804): `auto`, the shrink-wrapped
 * layout (Name `1fr`, every other track fitted to the rows on screen, the
 * narrow-pane fit dropping `FIT_DROP_ORDER`), or `manual`, Total Commander
 * style: every track a fixed width the user drags, the list scrolling sideways
 * when they sum wider than the pane, and any spare room left empty after the
 * last column, so every drag shows.
 *
 * Every function iterates the registry (`full-list-column-model.ts`), never a
 * named field, so a new column needs no change here. Pure, so the tab state,
 * the view, and the tests share one answer. Widths are STORED at text scale 1
 * and rendered at the effective scale, so a text-size change keeps their
 * proportions. `DETAILS.md` § "Resizable columns".
 */

import { ROW_INLINE_CHROME, TRACK_GAP } from './full-list-column-fit'
import {
  COLUMN_ORDER,
  DEFAULT_COLUMN_ORDER,
  orderedColumns,
  type ColumnId,
  type ColumnOrder,
  type OptionalColumn,
} from './full-list-column-model'

/**
 * A manual layout's widths in px. Only Name is required: a track with no stored
 * width renders at its auto width (a column the user never sized, or one added
 * after the layout was saved).
 */
export type ManualColumnWidths = { name: number } & Partial<Record<OptionalColumn, number>>

/** One tab's Full-view column widths. Persisted with the tab (`tab-types.ts`). */
export type ColumnWidthsState = { mode: 'auto' } | { mode: 'manual'; widths: ManualColumnWidths }

/**
 * The tracks builds before toggleable columns REQUIRE in a manual layout (they read
 * one missing any of these as auto). Every write keeps them (`withLegacyTracks`), so a
 * downgrade keeps the user's widths. Extra keys are ignored by those builds.
 */
const LEGACY_REQUIRED: readonly OptionalColumn[] = ['ext', 'size', 'date']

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

/** The optional tracks, left to right. */
const OPTIONAL_COLUMNS = COLUMN_ORDER.filter((c): c is OptionalColumn => c !== 'name')

/**
 * A persisted value read back as a state. Only Name is required; every other known
 * track is read when it's a valid width and skipped otherwise (it then renders at its
 * auto width). Anything without a valid Name (an older tab without the field, a
 * hand-edited file) is auto, so a bad value can never cost the user their tabs.
 */
export function parseColumnWidthsState(raw: unknown): ColumnWidthsState {
  if (typeof raw !== 'object' || raw === null) return autoColumnWidths()
  const obj = raw as Record<string, unknown>
  if (obj.mode !== 'manual' || typeof obj.widths !== 'object' || obj.widths === null) return autoColumnWidths()
  const w = obj.widths as Record<string, unknown>
  if (!isWidth(w.name)) return autoColumnWidths()
  const widths: ManualColumnWidths = { name: w.name }
  for (const column of OPTIONAL_COLUMNS) {
    const width = w[column]
    if (isWidth(width)) widths[column] = width
  }
  return { mode: 'manual', widths }
}

/** A deep copy: a new tab inherits its parent's state without sharing the object. */
export function copyColumnWidthsState(state: ColumnWidthsState): ColumnWidthsState {
  return state.mode === 'auto' ? autoColumnWidths() : { mode: 'manual', widths: { ...state.widths } }
}

/** Every stored width times `factor`, to a tenth of a pixel (stored values stay short in the JSON). */
function scaleWidths(widths: ManualColumnWidths, factor: number): ManualColumnWidths {
  const at = (w: number): number => Math.round(w * factor * 10) / 10
  const scaled: ManualColumnWidths = { name: at(widths.name) }
  for (const column of OPTIONAL_COLUMNS) {
    const width = widths[column]
    if (width !== undefined) scaled[column] = at(width)
  }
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

/**
 * The optional tracks a row draws. Name is always there, whether or not it's in the set.
 * Built by `FullList` from the tab's visibility, what the rows carry, and the fit.
 */
export type PresentColumns = ReadonlySet<ColumnId>

/** Every optional track's auto width: the measured ones plus the Git track's fixed width. */
export type AutoColumnWidths = Record<OptionalColumn, number>

export interface ColumnTrack {
  column: ColumnId
  /** The px the track renders at (in auto, Name's resolved `1fr`). */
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
 * The grid for one Full-view row. Auto keeps Name `1fr`; manual gives every track
 * its own fixed width, Name included (Total Commander's model), so a wide pane
 * leaves empty room after the last column and a narrow one overflows (scrolls)
 * sideways. A manual layout with no stored width for a track renders it at auto's.
 */
export function layoutColumns(args: {
  /** The scroller's `clientWidth` (scrollbar excluded); 0 while unmeasured. Auto's Name fills it; manual ignores it. */
  rowAreaWidth: number
  iconWidth: number
  present: PresentColumns
  auto: AutoColumnWidths
  /** The manual widths at the rendered scale, or `undefined` for auto. */
  manual?: ManualColumnWidths
  /** The tab's order for the tracks after Name; the default when absent. */
  order?: ColumnOrder
}): ColumnLayout {
  const { rowAreaWidth, iconWidth, present, auto, manual, order = DEFAULT_COLUMN_ORDER } = args
  const others = orderedColumns(order, present).map((column) => ({
    column,
    width: manual?.[column] ?? auto[column],
  }))
  // Every non-Name track costs its width plus one gap, the icon included.
  const fixed = iconWidth + TRACK_GAP + others.reduce((sum, t) => sum + t.width + TRACK_GAP, 0)
  const nameWidth = manual === undefined ? Math.max(0, rowAreaWidth - ROW_INLINE_CHROME - fixed) : manual.name
  const nameTrack = manual === undefined ? '1fr' : px(manual.name)
  return {
    gridTemplate: [px(iconWidth), nameTrack, ...others.map((t) => px(t.width))].join(' '),
    tracks: [{ column: 'name', width: nameWidth }, ...others],
    contentWidth: manual === undefined ? undefined : ROW_INLINE_CHROME + fixed + manual.name,
  }
}

export interface ColumnBorder {
  column: ColumnId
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

/** How far inside the pane a border the keys move stays, so it isn't flush with the edge. */
const BORDER_VIEW_MARGIN = 12

/** Where the rows have to be scrolled for the border at `x` to show, moving them no further than it takes. */
export function scrollLeftToShowBorder({
  x,
  scrollLeft,
  viewportWidth,
}: {
  x: number
  scrollLeft: number
  viewportWidth: number
}): number {
  const furthest = Math.max(0, x - BORDER_VIEW_MARGIN)
  const nearest = Math.min(furthest, Math.max(0, x + BORDER_VIEW_MARGIN - viewportWidth))
  return Math.min(furthest, Math.max(nearest, scrollLeft))
}

/**
 * `widths` with every `LEGACY_REQUIRED` track filled from `auto` where it's missing,
 * so a build from before toggleable columns still reads the layout as manual. Every
 * write of a manual layout goes through here (`full-list-columns.svelte.ts`'s commit).
 */
export function withLegacyTracks(widths: ManualColumnWidths, auto: AutoColumnWidths): ManualColumnWidths {
  const complete: ManualColumnWidths = { ...widths }
  // At least 1 px: auto measures Ext at 0 under "Show extension in name", and those builds read
  // a non-positive width as no layout at all (they don't draw that Ext track anyway).
  for (const column of LEGACY_REQUIRED) complete[column] ??= Math.max(1, Math.round(auto[column]))
  return complete
}

/**
 * A manual layout seeded from what's on screen, so leaving auto moves nothing: each
 * rendered track's width, plus the legacy tracks at their auto width when they're not
 * drawn right now (Ext under `showExtensionInName`, a hidden or fitted-out date). Any
 * other track not drawn stays unset and renders at its auto width when it shows. Name
 * is at least 1 px: manual renders it at exactly that width, and a stored 0 reads back
 * as auto.
 */
export function seedManualWidths(layout: ColumnLayout, auto: AutoColumnWidths): ManualColumnWidths {
  const widths: ManualColumnWidths = { name: 1 }
  for (const { column, width } of layout.tracks) {
    if (column === 'name') widths.name = Math.max(1, Math.round(width))
    else widths[column] = Math.round(width)
  }
  return withLegacyTracks(widths, auto)
}

/** Clamps a width into `[min, MAX_COLUMN_WIDTH]`, in whole px. */
export function clampColumnWidth(width: number, min: number): number {
  return Math.round(Math.min(MAX_COLUMN_WIDTH, Math.max(min, width)))
}

/** `widths` with `column` set to `width`, clamped to its minimum. */
export function withColumnWidth(
  widths: ManualColumnWidths,
  column: ColumnId,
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
