/**
 * The words and digits in the native file context menu's header line.
 *
 * The header names what the menu is about to act on: `photo.jpg · 2.1 MB` for one row,
 * `3 items · 3.2 MB` when the right-click landed inside a selection. Rust decides which
 * of those two shapes to draw — it owns the only fact that settles it, how many paths
 * the menu will act on — and this module supplies the text that goes in.
 *
 * ❗ Both halves are rendered HERE rather than in Rust, for one reason: locale-aware
 * number formatting. A size depends on `appearance.fileSizeFormat` and
 * `listing.sizeUnit` and only `#lib/units/byte-size.ts` honours them; a count needs the
 * active locale's grouping separator (`12,345` / `12.345`) and its plural category,
 * which `#lib/intl` has and `crate::intl`'s `menu_t` deliberately does not (it's a table
 * lookup with no ICU and no number formatting). Composing either in Rust would be a
 * second, worse implementation drifting from the pane's own status bar and size column,
 * with both on screen at once. See `src-tauri/src/menu/context_menu_header.rs`.
 *
 * ❌ No fallback number for a size that isn't honest: the header shows the name alone
 * rather than a zero the user would read as "empty".
 */

import { lastName } from '#lib/path/grammar.js'
import { formatSizeText } from './selection-info-utils'
import { holdsExtractableArchive } from '../pane/opening/extractable-archives'
import { hasSupportedArchiveExtension } from '../pane/volume/archive-paths'
import { shownSize, shownStatsSizes } from '../views/full-list-utils'
import type { ShownSizes } from '#lib/ipc/bindings.js'
import type { ListingStats } from '../types'
import { formatInteger } from '#lib/intl/number-format.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { getFileSizeFormat, getFileSizeUnit, getSizeDisplayMode } from '#lib/settings/reactive-settings.svelte.js'

/**
 * Whether the rows the menu acts on hold an archive Extract takes, which shows its row.
 *
 * By path, since a pane holds no rows for its selection, only the paths it just read for the menu.
 * `isDirectory` is what the caller knows: a folder named like an archive inside a mixed selection
 * reads as a file here, and Extract then skips it and says so.
 */
export function contextMenuHoldsArchive(rows: readonly { path: string; isDirectory: boolean }[]): boolean {
  return holdsExtractableArchive(
    rows.map(({ path, isDirectory }) => {
      const name = lastName(path)
      return { path, name, isDirectory, isArchive: !isDirectory && hasSupportedArchiveExtension(name) }
    }),
  )
}

/** What the size rule needs off a row. Both file panes' rows and search hits fit it. */
export interface SizedRow {
  isDirectory: boolean
  /**
   * The backend's per-row sizes under each "Size display" setting, so the header shows
   * what the row's Size cell shows. Absent when the backend sent none (a synthetic row).
   */
  shownSize?: ShownSizes | null
}

/**
 * The byte count the header should show for these rows, or `null` for "show none".
 * Each row counts the size its Size cell shows under the user's "Size display"
 * setting (the backend's `shownSize`), so the header agrees with the row it names.
 *
 * `null` whenever the answer wouldn't be honest:
 * - **no rows** — nothing to total;
 * - **any folder among them** — a folder's size is its subtree's, which the index may
 *   still be walking; the pane itself shows `<dir>` rather than a number for exactly
 *   this reason, and a header that guessed would contradict it;
 * - **any row with no size yet** — a partial sum understates the pile silently.
 */
export function contextMenuSizeBytes(rows: readonly SizedRow[]): number | null {
  if (rows.length === 0) return null
  const mode = getSizeDisplayMode()
  let total = 0
  for (const row of rows) {
    const size = row.isDirectory ? undefined : shownSize(row.shownSize, mode)
    if (size === undefined) return null
    total += size
  }
  return total
}

/**
 * The header's total for a right-click that landed INSIDE the pane's selection, read
 * off the same listing stats the status bar shows, or `null` for "show none".
 *
 * A pane can't hand {@link contextMenuSizeBytes} its rows (a 500k-row listing lives
 * outside reactivity by design), so it comes through the backend's totals instead —
 * with the same folder rule: any selected folder and there's no honest number, because
 * its recursive size may still be settling. Honours `listing.sizeDisplayMode`, so the
 * header agrees with the selection summary beside it.
 */
export function contextMenuSelectionSizeBytes(stats: ListingStats | null): number | null {
  if (!stats || (stats.selectedDirs ?? 0) > 0) return null
  return shownStatsSizes(stats, getSizeDisplayMode()).selected
}

/**
 * `bytes` as the text the header carries, or `undefined` for "no size to show" —
 * which is exactly what `showFileContextMenu`'s `target.sizeText` means when omitted.
 *
 * Reads the user's two size settings, so it renders exactly what the pane's size
 * column renders for the same number.
 */
export function contextMenuSizeText(bytes: number | null): string | undefined {
  if (bytes == null) return undefined
  return formatSizeText(bytes, { unit: getFileSizeUnit(), format: getFileSizeFormat() })
}

/**
 * How many rows the menu will act on, worded for the active language (`3 items`,
 * `12 345 objekt`), or `undefined` when the header won't use a count.
 *
 * `undefined` below two, because one row shows its filename instead — that's Rust's
 * rule and this mirrors it so a stray string never crosses. The count itself still
 * travels as `paths.length`, and the backend re-derives its own; this is only the
 * wording, which needs the locale's grouping separator and plural form.
 */
export function contextMenuCountText(count: number): string | undefined {
  if (count < 2) return undefined
  return tString('fileExplorer.contextMenu.itemCount', { count, countText: formatInteger(count) })
}
