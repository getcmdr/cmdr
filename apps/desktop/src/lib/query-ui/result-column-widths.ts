/**
 * Width declarations for the Search results table (icon | Name | Path | Size | Modified),
 * fed to `#lib/ui/ColumnList.svelte`, which owns the measuring and the split.
 *
 * Search: Size and Modified shrink-wrap to their widest cell; Name and Path share the rest by
 * max-min fairness, each measured off the row DATA. Selection: one folder, no Path column, so Name is the lone flex track beside fixed `10ch` / `16ch` and nothing is
 * measured. DETAILS.md § Column widths.
 */

import type { SearchResultEntry } from '#lib/tauri-commands/index.js'
import type { ColumnListColumn } from '#lib/ui/column-list-types.js'
import { coloredTagCount, tagClusterWidthPx } from '#lib/file-explorer/selection/tag-dots-utils.js'
import { sizeDisplayParts } from '#lib/ui/size-display.js'
import { formattedDate } from '#lib/settings/reactive-settings.svelte.js'
import { resultPathText } from './result-path-text'

/**
 * Floor on the Name track, in CSS pixels. A list of very short names shouldn't squeeze
 * the column down to a couple of glyphs, and a narrow dialog still leaves Name readable.
 */
export const NAME_COL_MIN_PX = 80

/** Floor on the Path track, in CSS pixels: room for at least `…` plus a short folder name. */
export const PATH_COL_MIN_PX = 120

/** The icon column's fixed track, in CSS pixels. */
export const ICON_TRACK_PX = 24

/** One row's cell texts, exactly as the row renders them. */
export interface ResultRowTexts {
  name: string
  /** The Path cell's whole text, before it's shortened. */
  path: string
  /** The Size cell's text; empty when the entry has no size. */
  size: string
  /** The Modified cell's text; empty when the entry has no date. */
  modified: string
}

/** The texts the cells render for an entry: its name, `resultPathText`, `<Size>`, and `<DateLabel>`. */
export function resultRowTexts(entry: SearchResultEntry): ResultRowTexts {
  return {
    name: entry.name,
    path: resultPathText(entry.parentPath),
    size:
      entry.size == null
        ? ''
        : sizeDisplayParts(entry.size)
            .map((p) => p.value)
            .join(''),
    modified: formattedDate(entry.modifiedAt).text,
  }
}

type ColumnSizing = Pick<ColumnListColumn<SearchResultEntry>, 'width' | 'demand'>

export function resultColumnWidths(
  showPathColumn: boolean,
  texts: (entry: SearchResultEntry) => ResultRowTexts = resultRowTexts,
): Record<'icon' | 'name' | 'path' | 'size' | 'modified', ColumnSizing> {
  const icon: ColumnSizing = { width: { kind: 'fixed', px: ICON_TRACK_PX } }
  const name: ColumnSizing = { width: { kind: 'share', minPx: NAME_COL_MIN_PX } }
  const path: ColumnSizing = { width: { kind: 'share', minPx: PATH_COL_MIN_PX } }
  if (!showPathColumn) {
    return {
      icon,
      name,
      path,
      size: { width: { kind: 'fixed', ch: 10 } },
      modified: { width: { kind: 'fixed', ch: 16 } },
    }
  }
  return {
    icon,
    name: {
      ...name,
      demand: ({ row, measure }) => measure.text(texts(row).name) + tagClusterWidthPx(coloredTagCount(row.tags)),
    },
    path: {
      ...path,
      demand: ({ row, measure }) => measure.text(texts(row).path),
    },
    size: {
      width: { kind: 'fit', fallback: { kind: 'fixed', ch: 10 } },
      demand: ({ row, measure }) => measure.tabular(texts(row).size),
    },
    modified: {
      width: { kind: 'fit', fallback: { kind: 'fixed', ch: 16 } },
      demand: ({ row, measure }) => measure.tabular(texts(row).modified),
    },
  }
}
