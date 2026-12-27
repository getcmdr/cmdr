/**
 * Full view's column registry: the ONE place that knows which columns exist, their
 * default order, which the user can toggle, which a narrow pane drops first, what each
 * sorts by, and the per-tab order the user drags them into. Order, visibility, fit, and
 * widths all iterate these constants, so a new column is an entry here plus a cell in
 * `FullList.svelte`.
 * ❌ No `if (column === 'tags')` ladders elsewhere. `DETAILS.md` § "Column model".
 *
 * Pure, so the tab state, the view, the menus, and the tests share one answer.
 */

import type { FullColumn } from '#lib/ipc/bindings.js'

/** Every Full-view track after the icon. */
export type ColumnId = 'name' | 'git' | 'ext' | 'tags' | 'size' | 'date' | 'attributes'

/** Every track but Name, which is always there. */
export type OptionalColumn = Exclude<ColumnId, 'name'>

/**
 * The tracks left to right, after the icon, in a tab nobody reordered. Tags sits right
 * after Ext, where its dots used to ride. A tab's own order is its `ColumnOrder`.
 */
export const COLUMN_ORDER: readonly ColumnId[] = ['name', 'git', 'ext', 'tags', 'size', 'date', 'attributes']

/**
 * The columns the user shows or hides (View > Columns, the header's right-click menu,
 * the palette). Ext follows `listing.showExtensionInName` and Git is automatic, so
 * neither is here. Generated from Rust's `cmdr_menu::columns::FullColumn`, so the menus
 * and this registry can't drift apart.
 */
export type ToggleableColumn = FullColumn

/** The toggleable columns in menu order (also the persisted array's order, so the JSON stays stable). */
export const TOGGLEABLE_COLUMNS: readonly ToggleableColumn[] = ['tags', 'size', 'date', 'attributes']

/** Which toggleable columns a tab shows. Persisted with the tab (`tab-types.ts`). */
export type VisibleColumns = ReadonlySet<ToggleableColumn>

/** Size and Date, so tabs saved before columns were toggleable look the same. */
export const DEFAULT_VISIBLE: VisibleColumns = new Set<ToggleableColumn>(['size', 'date'])

/** What a too-narrow pane drops first (auto widths only); Name, Git, and Size never drop. */
export const FIT_DROP_ORDER: readonly OptionalColumn[] = ['attributes', 'tags', 'date', 'ext']

export function isToggleableColumn(value: unknown): value is ToggleableColumn {
  return typeof value === 'string' && (TOGGLEABLE_COLUMNS as readonly string[]).includes(value)
}

/**
 * A persisted value read back as a visibility set. Absent or malformed (a tab saved
 * before this feature, a hand-edited file) is `DEFAULT_VISIBLE`, unknown ids drop (a
 * file from a newer build), and an empty array is a valid "all off".
 */
export function parseVisibleColumns(raw: unknown): VisibleColumns {
  if (!Array.isArray(raw)) return new Set(DEFAULT_VISIBLE)
  return new Set(raw.filter(isToggleableColumn))
}

/** The set as a stable array, in `TOGGLEABLE_COLUMNS` order. */
export function serializeVisibleColumns(visible: VisibleColumns): ToggleableColumn[] {
  return TOGGLEABLE_COLUMNS.filter((column) => visible.has(column))
}

/** A copy: a new tab inherits its parent's columns without sharing the set. */
export function copyVisibleColumns(visible: VisibleColumns): VisibleColumns {
  return new Set(visible)
}

/** `visible` with `column` turned on or off: a new set, so two tabs never share one. */
export function withColumnVisible(visible: VisibleColumns, column: ToggleableColumn, on: boolean): VisibleColumns {
  const next = new Set(visible)
  if (on) next.add(column)
  else next.delete(column)
  return next
}

/**
 * A tab's order for every track but Name, which always comes first (the `1fr` track, the
 * row's identity, where the rename field opens). Always a permutation of all six, hidden
 * ones included, so a column toggled back on returns where the user put it. Persisted
 * with the tab (`tab-types.ts`). `DETAILS.md` § "Reordering columns".
 */
export type ColumnOrder = readonly OptionalColumn[]

/** The order of a tab nobody reordered: `COLUMN_ORDER` without Name. */
export const DEFAULT_COLUMN_ORDER: ColumnOrder = COLUMN_ORDER.filter((c): c is OptionalColumn => c !== 'name')

function isOptionalColumn(value: unknown): value is OptionalColumn {
  return typeof value === 'string' && (DEFAULT_COLUMN_ORDER as readonly string[]).includes(value)
}

/**
 * A persisted value read back as an order. Absent or malformed (a tab saved before
 * reordering, a hand-edited file) is the default; unknown ids and repeats drop (a file
 * from a newer build); a column the value lacks goes back right after the nearest column
 * that precedes it by default, so a newly added column lands where a fresh tab has it.
 */
export function parseColumnOrder(raw: unknown): OptionalColumn[] {
  if (!Array.isArray(raw)) return [...DEFAULT_COLUMN_ORDER]
  const order: OptionalColumn[] = []
  for (const value of raw) if (isOptionalColumn(value) && !order.includes(value)) order.push(value)
  DEFAULT_COLUMN_ORDER.forEach((column, defaultIndex) => {
    if (order.includes(column)) return
    const predecessor = DEFAULT_COLUMN_ORDER.slice(0, defaultIndex).findLast((c) => order.includes(c))
    order.splice(predecessor === undefined ? 0 : order.indexOf(predecessor) + 1, 0, column)
  })
  return order
}

/** A copy: a new tab inherits its parent's order without sharing the array. */
export function copyColumnOrder(order: ColumnOrder): OptionalColumn[] {
  return [...order]
}

/** The tracks whose cells give way to the rename field when they sit right after Name: the name's own parts. */
const RENAME_SLOT_COLUMNS: ReadonlySet<OptionalColumn> = new Set(['git', 'ext'])

/**
 * The shown tracks the rename field spans along with Name: Git and Ext while they sit right
 * after it (`shown` is left to right), so the field gets their room as it always has. Moved
 * away from Name, they keep drawing their cells during a rename, and the field stops at the
 * first other column.
 */
export function renameSlotCovers(shown: readonly OptionalColumn[]): OptionalColumn[] {
  const covers: OptionalColumn[] = []
  for (const column of shown) {
    if (!RENAME_SLOT_COLUMNS.has(column)) break
    covers.push(column)
  }
  return covers
}

/** The `shown` columns (Name ignored) in the tab's order. */
export function orderedColumns(order: ColumnOrder, shown: ReadonlySet<ColumnId>): OptionalColumn[] {
  return order.filter((column) => shown.has(column))
}

/**
 * `order` with `column` moved to index `toIndex` among the columns on screen (`shown`, in
 * order, `column` included). `toIndex` counts with `column` already taken out, which is
 * what a drop slot and a one-step keyboard move both give. Hidden columns keep their
 * place: `column` lands right before the shown column it now precedes, or right after
 * the last shown one. A new array; `order` is untouched.
 */
export function moveColumnAmong(
  order: ColumnOrder,
  shown: readonly OptionalColumn[],
  column: OptionalColumn,
  toIndex: number,
): OptionalColumn[] {
  const others = shown.filter((c) => c !== column)
  if (others.length === 0) return [...order]
  const next = order.filter((c) => c !== column)
  const clamped = Math.max(0, Math.min(others.length, toIndex))
  const at = clamped < others.length ? next.indexOf(others[clamped]) : next.indexOf(others[others.length - 1]) + 1
  next.splice(at, 0, column)
  return next
}
