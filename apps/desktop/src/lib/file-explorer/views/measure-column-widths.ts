/**
 * Shrink-wraps the Ext / Size / date columns in FullList to the narrowest width
 * that fits the currently loaded entries plus the header label. Uses `@chenglou/pretext`
 * for pixel-accurate text measurement without DOM reflow.
 *
 * Only measures entries already cached on the client. For 500+ file directories
 * the width refines as more of the prefetch buffer streams in.
 */

import * as pretext from '@chenglou/pretext'

import { formatSizeForDisplay } from '../selection/selection-info-utils'
import type { FileEntry, SortColumn } from '../types'
import type { FileSizeFormat, FileSizeUnit } from '#lib/settings/types.js'
import { joinSegments, type FormattedDate } from '#lib/settings/format-utils.js'
import { createPretextMeasure } from '#lib/utils/shorten-middle.js'
import { getEffectiveScale, onDebouncedScaleChange } from '#lib/text-size.svelte.js'
import { paneCanvasFont } from '#lib/font-metrics/pane-font-size.js'
import { onPaneFontChanged } from '#lib/font-metrics/pane-font.js'

import type { DirStats } from './file-list-utils'
import { coloredTagCount, tagClusterWidthPx } from '../selection/tag-dots-utils'
import { tagsCellParts, tagsCellWidthPx } from './tags-cell'
import { attributesCellText } from './attributes-cell'
import { nameKindOf } from '#lib/utils/file-extension.js'
import {
  getNameColumnText,
  getDirSizeDisplayState,
  LOWER_BOUND_GLYPH,
  extCellText,
  shownSize,
  showsPausedSizeWarning,
  wordGitMeta,
} from './full-list-utils'
import { tString } from '#lib/intl/messages.svelte.js'
import { dateHeaderSortColumn, dateOf, headerLabelKey, type DateColumn } from '../displayed-date'
import type { ColumnId, OptionalColumn } from './full-list-column-model'

/**
 * The measured Full-view tracks: every optional column but Git, whose width is fixed.
 * Tags and Attributes measure their header label alone until their cells exist.
 */
export type ColumnWidths = Record<Exclude<OptionalColumn, 'git'>, number>

/**
 * Builds the CSS `font` shorthand for `.col-date`, `.col-size`, `.col-ext`
 * scaled by the current effective text size, in the weight and family the rows
 * render in (`paneCanvasFont`: the resolved `--font-pane`, so Segoe UI under the
 * Windows look and a theme's face under a theme). Pretext's README warns
 * `system-ui` is unsafe for layout accuracy; every look's stack names a concrete
 * family first (`-apple-system`, `'Segoe UI Variable Text'`), so `system-ui` is
 * only ever a late fallback.
 */
function buildFont(scale: number): string {
  return paneCanvasFont(scale)
}

/**
 * Header overhead inside `SortableHeader` for the column currently being sorted:
 * 4px flex gap + 8px caret. The button's 4px horizontal padding is canceled
 * by an equal negative horizontal margin, so the label lines up with the data
 * cells below: only the gap+caret count toward the column track width.
 */
const HEADER_CHROME_ACTIVE = 12

/**
 * Header overhead for a column that isn't being sorted: the caret is
 * `display: none`, which collapses both the glyph and the flex gap. The
 * button's padding is offset by the negative margin, so the label is flush
 * against the track edges and chrome is zero. Every column gets this on a pane
 * with `sortBy: null`, which draws no caret anywhere.
 */
const HEADER_CHROME_INACTIVE = 0

/**
 * The fallback glyph `SortableHeader` draws beside the date label while a requested date sort
 * falls back to Modified: the button's 4px flex gap, `StatusGlyph`'s 2px left margin, and its
 * 12px icon. Mirrors `SortableHeader.svelte` and `StatusGlyph.svelte`; change them together.
 */
const HEADER_FALLBACK_GLYPH = 18

/**
 * The Sort by menu button that shares the date track with its header, always: `DateSortMenuButton`'s
 * 12px icon (its padding is canceled by an equal negative margin) plus `.header-date`'s 8px gap.
 * Mirrors `DateSortMenuButton.svelte` and `FullListHeader.svelte`; change them together.
 */
const HEADER_DATE_SORT_MENU_BUTTON = 20

/**
 * Per-cell measurement safety pad in CSS pixels.
 *
 * Pretext measures via canvas, the file list renders via DOM. On macOS
 * WKWebView the two paths can disagree on glyph advance widths by a fraction
 * of a pixel even with the same `-apple-system` font and the same integer
 * pixel size: canvas returns CoreText's typographic advance, the DOM lays
 * out with end-side antialiasing bleed and inline-block subpixel rounding.
 * The gap is invisible on most strings but accumulates on certain digit
 * combinations (a `00:NN` time renders ~1 px wider than pretext measures),
 * causing the date column to ellipsize for one or two rows while every
 * other entry in the same listing fits perfectly. 2 px covers the worst case
 * we've seen with the iso `YYYY-MM-DD HH:mm` format and is small enough
 * to be invisible in the overall layout.
 */
const MEASUREMENT_SAFETY_PAD = 2

/** 12px icon + 2px (--spacing-xxs) left margin = 14px per size-column indicator. */
const SIZE_ICON_WIDTH = 14

/** Floor widths so empty or near-empty directories don't collapse the column to zero. */
const MIN_EXT_WIDTH = 28
/** The Ext floor at the current text size: `MIN_EXT_WIDTH` is its 100 % width. */
const extFloor = (): number => Math.round(MIN_EXT_WIDTH * getEffectiveScale())
const MIN_SIZE_WIDTH = 40
const MIN_DATE_WIDTH = 70

/**
 * Cap-width sample for the Ext column. A pathological extension like
 * `extension-extension-extension-…` would otherwise stretch the column wide
 * enough to push the rest of the row off-screen. The sample is measured with
 * pretext at the current font, so the cap scales with font size/family.
 * `extensionxx` ≈ 11 chars, generous enough for real-world long extensions
 * (`controller`, `component`) without truncating, and just over the literal
 * word "extension" so that word itself never gets clipped.
 */
const EXT_CAP_SAMPLE = 'extensionxx'

/**
 * The Ext cap when the column carries prose (`ListWords.extIsProse`: a share's
 * description). About 33 characters: room for real descriptions ("System default
 * share", "Naspolya main share") in full, while a run-on one still ellipsizes
 * rather than squeezing Name. Measured like `EXT_CAP_SAMPLE`, so it scales too.
 */
const PROSE_CAP_SAMPLE = 'description'.repeat(3)

/**
 * The Tags cap: about 24 characters, so a long tag list ellipsizes rather than squeezing Name.
 * Measured like `EXT_CAP_SAMPLE`, so it scales with the font.
 */
const TAGS_CAP_SAMPLE = 'tagname'.repeat(4)

let measureWidthCached: ((text: string) => number) | null = null
let measureUnavailable = false
let cachedScale = 0

/**
 * The font's widest decimal digit at the current scale. The Size and date
 * columns render with `font-variant-numeric: tabular-nums`, so every digit
 * takes the same advance, but canvas/pretext can't measure that feature (the
 * canvas `font` shorthand has no tabular-nums slot). We model it by measuring
 * each numeric string as if all its digits were this one, which matches the
 * tabular advance (slightly over-estimating, so the column never clips).
 * Recomputed whenever the measurer rebuilds (scale change).
 */
let widestDigit = '0'

function computeWidestDigit(measure: (text: string) => number): string {
  let best = '0'
  let bestWidth = -1
  for (const digit of '0123456789') {
    const w = measure(digit)
    if (w > bestWidth) {
      bestWidth = w
      best = digit
    }
  }
  return best
}

/** Substitute every digit with the widest one to model tabular-figure rendering. */
function tabularize(text: string): string {
  return text.replace(/[0-9]/g, widestDigit)
}

/**
 * Subscribe once to "settled" scale changes and to pane font changes (a theme's
 * family, size, or weight), and invalidate the pretext measurer so the next
 * `getMeasure` call rebuilds it with the new font.
 *
 * Why "debounced" rather than reactive: pretext rebuilds are fast but the
 * follow-up column-width recomputes aren't free, and we don't want to thrash
 * during slider drag. The CSS layer reflows immediately via `--text-scale`;
 * this path catches up after the user releases.
 */
function forgetMeasure(): void {
  measureWidthCached = null
  measureUnavailable = false
  cachedScale = 0
}
if (typeof window !== 'undefined') {
  onDebouncedScaleChange(forgetMeasure)
  onPaneFontChanged(forgetMeasure)
}

function getMeasure(): ((text: string) => number) | null {
  const scale = getEffectiveScale()
  if (measureWidthCached && scale === cachedScale) return measureWidthCached
  if (measureUnavailable && scale === cachedScale) return null
  if (typeof document === 'undefined') return null
  // Guard the first call: pretext relies on Canvas 2D, which jsdom doesn't implement.
  // If that's the environment (unit tests rendering FullList), fall back to floor widths
  // forever instead of throwing on every render.
  try {
    const candidate = createPretextMeasure(buildFont(scale), pretext)
    candidate('probe')
    measureWidthCached = candidate
    widestDigit = computeWidestDigit(candidate)
    cachedScale = scale
    measureUnavailable = false
    return measureWidthCached
  } catch {
    measureUnavailable = true
    cachedScale = scale
    return null
  }
}

/** Exposed for tests to inject a fake measurer. */
export function _setMeasureForTests(fn: ((text: string) => number) | null): void {
  measureWidthCached = fn
  measureUnavailable = false
  widestDigit = fn ? computeWidestDigit(fn) : '0'
}

export interface SizeFormatOpts {
  unit: FileSizeUnit
  format: FileSizeFormat
}

/**
 * The full size-cell string as it appears in the DOM. In raw-bytes mode this
 * is the concatenation of the triad chunks (with their locale group separators);
 * in human-friendly mode it's something like "1.02 MB" / "1,02 MB". Render and
 * measure read the SAME locale via `formatSizeForDisplay`, so the separator
 * matches in both paths (the tabular-nums model in `tabularize` only touches
 * digits, so a non-ASCII separator is measured at its real width).
 */
function sizeCellText(bytes: number, opts: SizeFormatOpts): string {
  return formatSizeForDisplay(bytes, opts)
    .map((t) => t.value)
    .join('')
}

function sizeTextForEntry(
  entry: FileEntry,
  sizeDisplayMode: 'smart' | 'logical' | 'physical',
  sizeFormatOpts: SizeFormatOpts,
  isRestricted: boolean,
  isUpdating: boolean,
): string {
  // TCC-restricted entries render `<no perms>` instead of the misleading `0`
  // the indexer recorded after a denied scan. Keep this BEFORE the git check:
  // restricted state takes priority over a virtual git row's wording (which
  // wouldn't apply to favorites anyway).
  if (isRestricted) return tString('fileExplorer.dirSize.noPerms')
  // A virtual git row words its own Size cell (`+12 / -3`, `5 files`, …);
  // measure that instead of the byte format. Same helper the renderer calls,
  // so the two can't drift apart on a copy edit or a locale switch.
  if (entry.gitMeta != null) {
    return wordGitMeta(entry.gitMeta).override ?? ''
  }
  if (entry.isDirectory) {
    const s = shownSize(entry.shownSize, sizeDisplayMode)
    // Mirror FullList's honest-size render decision (same `getDirSizeDisplayState`):
    // `'dir'`/`'scanning'` (size unknown — not enriched yet, or an incomplete subtree
    // with nothing known below) → the `<dir>` placeholder; lower-bound → `≥` prefix +
    // size; otherwise the formatted size. The hourglass is reserved separately.
    //
    // ⚠️ `isUpdating` has to reach this call: an in-flux row drops its `≥`, so
    // measuring without the flag reserves a glyph the cell never draws and the
    // shrink-wrapped column sits a character too wide on every such row.
    const state = getDirSizeDisplayState(s, entry.recursiveSizeComplete, entry.recursiveSizeStale, isUpdating)
    if (state === 'dir' || state === 'scanning') return tString('fileExplorer.dirSize.dirPlaceholder')
    const prefix = state === 'lower-bound' ? LOWER_BOUND_GLYPH : ''
    return prefix + sizeCellText(s ?? 0, sizeFormatOpts)
  }
  const s = shownSize(entry.shownSize, sizeDisplayMode)
  return s !== undefined ? sizeCellText(s, sizeFormatOpts) : ''
}

/**
 * Whether this row's size cell draws the paused-for-disk-space warning. Mirrors
 * FullList: a restricted row or a virtual git row shows an override, never a size,
 * so neither carries it.
 */
function pausedWarningForEntry(
  entry: FileEntry,
  ctx: Pick<FoldEntriesContext, 'sizesPaused' | 'sizeDisplayMode'>,
  isRestricted: boolean,
  isUpdating: boolean,
): boolean {
  if (!ctx.sizesPaused || !entry.isDirectory || isRestricted || entry.gitMeta != null) return false
  const s = shownSize(entry.shownSize, ctx.sizeDisplayMode)
  const state = getDirSizeDisplayState(s, entry.recursiveSizeComplete, entry.recursiveSizeStale, isUpdating)
  return showsPausedSizeWarning(state, true)
}

/** Pixel width of the size-column icons that follow the text for this row. */
function sizeIconSuffixForEntry(
  entry: FileEntry,
  showSizeMismatchWarning: boolean,
  isUpdating: boolean,
  pausedWarning: boolean,
): number {
  let suffix = 0
  if (pausedWarning) suffix += SIZE_ICON_WIDTH
  if (entry.isDirectory) {
    // FullList draws the hourglass whenever the dir's size is in flux: any
    // size-bearing state plus the `<dir>` placeholder (`'dir'`/`'scanning'`) show
    // it. Reserve the icon width here so the shrink-wrapped column doesn't clip
    // the glyph.
    //
    // ⚠️ The answer is PER ROW, and the caller derives it from the very function
    // its size cell renders from. It has to be the same one: once a walk lights
    // up some rows and not others, a per-volume answer here reserves width on the
    // wrong ones and clips the glyph on exactly the rows that show it.
    if (isUpdating) suffix += SIZE_ICON_WIDTH
  }
  if (showSizeMismatchWarning && entry.shownSize?.onDiskDiffers === true) suffix += SIZE_ICON_WIDTH
  return suffix
}

/**
 * Compute the shrink-wrapped Ext / Size / date column widths for the FullList.
 * Measures only `entries` plus the optional `parentDirStats` (shown on the ".." row).
 * Fully client-side, no disk/IPC calls.
 */
export function computeFullListColumnWidths(args: {
  entries: FileEntry[]
  parentDirStats?: DirStats | null
  /** Whether the ".." row is in sight: it reads `<dir>` while its folder's size is unknown. */
  showsParentRow?: boolean
  formattedDate: (timestamp: number) => FormattedDate
  sizeDisplayMode: 'smart' | 'logical' | 'physical'
  /** Whether THIS row's folder size is in flux, so the size cell draws an
   *  hourglass after the text. ⚠️ Pass the same function the size cell renders
   *  from (`isDirSizeUpdating` over the pane's walked ground), or the reserved
   *  width and the drawn glyph disagree row by row. */
  isSizeUpdating: (entry: FileEntry) => boolean
  /** This pane's drive has its index paused for disk space, so every folder size
   *  carries a warning glyph (`showsPausedSizeWarning`). Defaults to `false`. */
  sizesPaused?: boolean
  showSizeMismatchWarning: boolean
  /** The REQUESTED sort column (it decides which header draws a caret), or `null` when the rows are in no column's order. */
  sortBy: SortColumn | null
  /** The date the date column shows (`displayedDateColumn`): its header label and its cells. */
  dateColumn: DateColumn
  /** Whether the date header carries the fallback glyph (`SortableHeader`'s `fallbackNote`). */
  dateFallbackGlyph?: boolean
  sizeFormatOpts: SizeFormatOpts
  /** Returns `true` for paths in the TCC-restricted set so the size cell
   * widths account for the `<no perms>` override. Defaults to never-restricted. */
  isRestricted?: (path: string) => boolean
  /**
   * When `true` (the `listing.showExtensionInName` setting), the full filename
   * lives in the Name column and the Ext column is hidden, so we reserve no Ext
   * width (`ext: 0`). Mirrors `FullList.svelte`, which drops the Ext track from
   * the grid template in this mode. Defaults to the split layout.
   */
  showExtensionInName?: boolean
  /** The Ext header's words when the pane's kind names it otherwise (`ListWords.extHeader`). */
  extHeader?: string
  /** The Ext cells carry prose (`ListWords.extIsProse`), capped at `PROSE_CAP_SAMPLE`. Defaults to extensions. */
  extProse?: boolean
  /** The date header's words when the pane's kind names it otherwise (`ListWords.dateHeader`). */
  dateHeader?: string
  /** The Tags column is on, so its cells count. Off, the track measures its header alone. */
  measureTags?: boolean
  /** The Attributes column is on, so its cells count. Off, the track measures its header alone. */
  measureAttributes?: boolean
}): ColumnWidths {
  const {
    entries,
    parentDirStats,
    formattedDate,
    sizeDisplayMode,
    isSizeUpdating,
    sizesPaused = false,
    showSizeMismatchWarning,
    sortBy,
    dateColumn,
    dateFallbackGlyph = false,
    sizeFormatOpts,
    isRestricted,
    showExtensionInName = false,
    extHeader,
    extProse = false,
    dateHeader,
  } = args

  const measure = getMeasure()
  if (!measure) {
    return {
      ext: showExtensionInName ? 0 : extFloor(),
      tags: MIN_SIZE_WIDTH,
      size: MIN_SIZE_WIDTH,
      date: MIN_DATE_WIDTH,
      attributes: MIN_SIZE_WIDTH,
    }
  }

  // Size and date render with tabular figures (`font-variant-numeric: tabular-nums`),
  // so measure their digits at the widest-digit advance to match. Ext and the
  // headers render proportionally, so they use the plain `measure`.
  const measureNum = (text: string): number => measure(tabularize(text))

  const chromeFor = (column: SortColumn): number => (sortBy === column ? HEADER_CHROME_ACTIVE : HEADER_CHROME_INACTIVE)

  // Start with header widths (the column must fit its header regardless of data).
  let extMax = measure(extHeader ?? tString('fileExplorer.columns.ext')) + chromeFor('extension')
  let sizeMax = measure(tString('fileExplorer.columns.size')) + chromeFor('size')
  // The date header sorts by the requested date (`dateHeaderSortColumn`), so it's active for any
  // date sort while its label names the date it shows. Its Sort by menu button rides in the same track.
  let dateMax =
    measure(dateHeader ?? tString(headerLabelKey(dateColumn))) +
    chromeFor(dateHeaderSortColumn(sortBy)) +
    (dateFallbackGlyph ? HEADER_FALLBACK_GLYPH : 0) +
    HEADER_DATE_SORT_MENU_BUTTON
  let tagsMax = measure(tString('fileExplorer.columns.tags')) + chromeFor('tags')
  let attributesMax = measure(tString('fileExplorer.columns.attributes')) + chromeFor('attributes')

  // Cap on per-row Ext text width so a single pathological extension can't
  // push the rest of the row off-screen. Compared against the row's text-only
  // measurement (no chrome), so the header bound (`measure('Ext') + chrome`)
  // can still win when no real extension is wider. Prose gets a sentence's width.
  const extCap = measure(extProse ? PROSE_CAP_SAMPLE : EXT_CAP_SAMPLE)

  // Per-row icons in the size column live to the right of the text; count the
  // widest icon suffix we've seen so we can add it to the data width.
  let sizeIconSuffixMax = 0

  const rowResult = foldEntries(entries, {
    measure,
    measureNum,
    extMax,
    extCap,
    sizeMax,
    sizeIconSuffixMax,
    dateMax,
    sizeDisplayMode,
    isSizeUpdating,
    sizesPaused,
    showSizeMismatchWarning,
    sizeFormatOpts,
    isRestricted,
    formattedDate,
    dateColumn,
    tagsMax,
    tagsCap: measure(TAGS_CAP_SAMPLE),
    measureTags: args.measureTags === true,
    attributesMax,
    measureAttributes: args.measureAttributes === true,
  })
  extMax = rowResult.extMax
  sizeMax = rowResult.sizeMax
  sizeIconSuffixMax = rowResult.sizeIconSuffixMax
  dateMax = rowResult.dateMax
  tagsMax = rowResult.tagsMax
  attributesMax = rowResult.attributesMax

  // The ".." row borrows the current folder's recursive size, often the largest
  // number in the listing, so fold it in or the column snaps wider the moment it loads.
  const parentSize = parentDirStats ? shownSize(parentDirStats.shownSize, sizeDisplayMode) : undefined
  if (parentSize !== undefined) {
    sizeMax = Math.max(sizeMax, measureNum(sizeCellText(parentSize, sizeFormatOpts)) + sizeIconSuffixMax)
  } else if (args.showsParentRow === true) {
    sizeMax = Math.max(sizeMax, measureNum(tString('fileExplorer.dirSize.dirPlaceholder')))
  }

  return {
    // The Ext column is hidden when the extension rides in the Name column, so
    // reserve no width for it (the grid template drops the track to match).
    ext: showExtensionInName ? 0 : Math.max(extFloor(), Math.ceil(extMax + MEASUREMENT_SAFETY_PAD)),
    tags: Math.ceil(tagsMax + MEASUREMENT_SAFETY_PAD),
    size: Math.max(MIN_SIZE_WIDTH, Math.ceil(sizeMax + MEASUREMENT_SAFETY_PAD)),
    date: Math.max(MIN_DATE_WIDTH, Math.ceil(dateMax + MEASUREMENT_SAFETY_PAD)),
    attributes: Math.ceil(attributesMax + MEASUREMENT_SAFETY_PAD),
  }
}

/**
 * Per-entry fold: walks the visible entries and accumulates the max ext width,
 * max size-cell width (text + icon suffix), and the max date-cell width. Extracted
 * from `computeFullListColumnWidths` to keep the latter under the cyclomatic
 * complexity cap; the math itself is unchanged.
 */
interface FoldEntriesContext {
  measure: (text: string) => number
  measureNum: (text: string) => number
  extMax: number
  extCap: number
  sizeMax: number
  sizeIconSuffixMax: number
  dateMax: number
  sizeDisplayMode: 'smart' | 'logical' | 'physical'
  isSizeUpdating: (entry: FileEntry) => boolean
  sizesPaused: boolean
  showSizeMismatchWarning: boolean
  sizeFormatOpts: SizeFormatOpts
  isRestricted?: (path: string) => boolean
  formattedDate: (timestamp: number) => FormattedDate
  dateColumn: DateColumn
  tagsMax: number
  tagsCap: number
  measureTags: boolean
  attributesMax: number
  measureAttributes: boolean
}

/** The Tags and Attributes cells of one row, through the same functions the renderer calls. */
function foldTagsAndAttributes(
  entry: FileEntry,
  ctx: Pick<FoldEntriesContext, 'measure' | 'tagsCap' | 'measureTags' | 'measureAttributes'>,
  max: { tagsMax: number; attributesMax: number },
): { tagsMax: number; attributesMax: number } {
  let { tagsMax, attributesMax } = max
  if (ctx.measureTags) {
    tagsMax = Math.max(tagsMax, Math.min(tagsCellWidthPx(tagsCellParts(entry.tags), ctx.measure), ctx.tagsCap))
  }
  if (ctx.measureAttributes) {
    const text = attributesCellText(entry.permissions, entry.listedFlags).text
    if (text) attributesMax = Math.max(attributesMax, ctx.measure(text))
  }
  return { tagsMax, attributesMax }
}

function foldEntries(
  entries: FileEntry[],
  ctx: FoldEntriesContext,
): {
  extMax: number
  sizeMax: number
  sizeIconSuffixMax: number
  dateMax: number
  tagsMax: number
  attributesMax: number
} {
  let { extMax, sizeMax, sizeIconSuffixMax, dateMax, tagsMax, attributesMax } = ctx
  for (const entry of entries) {
    const cells = foldTagsAndAttributes(entry, ctx, { tagsMax, attributesMax })
    tagsMax = cells.tagsMax
    attributesMax = cells.attributesMax
    const ext = extCellText(entry)
    if (ext) {
      const w = Math.min(ctx.measure(ext), ctx.extCap)
      if (w > extMax) extMax = w
    }

    // One per-row answer, read by both the text (does it carry a `≥`?) and the
    // icon suffix (does it carry an hourglass?) — the same one the size cell
    // renders from, or the two drift.
    const updating = ctx.isSizeUpdating(entry)
    const restricted = ctx.isRestricted?.(entry.path) ?? false
    const sizeText = sizeTextForEntry(entry, ctx.sizeDisplayMode, ctx.sizeFormatOpts, restricted, updating)
    const iconSuffix = sizeIconSuffixForEntry(
      entry,
      ctx.showSizeMismatchWarning,
      updating,
      pausedWarningForEntry(entry, ctx, restricted, updating),
    )
    const rowSize = (sizeText ? ctx.measureNum(sizeText) : 0) + iconSuffix
    if (rowSize > sizeMax) sizeMax = rowSize
    if (iconSuffix > sizeIconSuffixMax) sizeIconSuffixMax = iconSuffix

    // `dateOf` reads IPC's `null` as no date: `formattedDate(null)` used to throw upstream
    // (the F8-after-volume-switch killer).
    const date = dateOf(entry, ctx.dateColumn)
    if (date !== undefined) {
      const w = ctx.measureNum(joinSegments(ctx.formattedDate(date).segments))
      if (w > dateMax) dateMax = w
    }
  }
  return { extMax, sizeMax, sizeIconSuffixMax, dateMax, tagsMax, attributesMax }
}

/**
 * The column widths to apply, holding the Size column steady while the rows on screen stay the same.
 *
 * Index updates rewrite folder sizes in place, and a folder's hourglass or unit coming and going moves
 * the shrink-wrapped Size width back and forth. Each move runs the grid's 300 ms transition over every
 * row, which on a pane sitting on `~` under ordinary background writes meant a transition every few
 * seconds for a change nobody asked for. So while the rows are the same ones (`sameRows`), Size grows at
 * once but never shrinks; any change to which rows are on screen, or to how they're measured, lets it
 * shrink-wrap again. No other track moves on index updates, so the rest always follow `next`.
 *
 * Returns `previous` itself when nothing moved, so the caller can skip the write.
 */
export function holdSizeColumnWidth(args: {
  previous: ColumnWidths
  next: ColumnWidths
  sameRows: boolean
}): ColumnWidths {
  const { previous, next, sameRows } = args
  const held: ColumnWidths = { ...next, size: sameRows ? Math.max(previous.size, next.size) : next.size }
  const columns = Object.keys(held) as (keyof ColumnWidths)[]
  return columns.some((column) => held[column] !== previous[column]) ? held : previous
}

/**
 * A `StatusGlyph` after a name (restricted, cold storage): its 12px icon plus its 2px left
 * margin. Mirrors `StatusGlyph.svelte`; change them together.
 */
const NAME_STATUS_GLYPH = 14

/** The `.header-name-ext` gap between the split Name and Ext triggers (`--spacing-sm`). */
const HEADER_SPLIT_GAP = 8

/** The Git header's floor, at 100 % text size: its short label plus breathing room. */
const MIN_GIT_WIDTH = 20

/** Every column's drag floor: its header label plus the sort caret's allowance. */
export type ColumnMinWidths = Record<ColumnId, number>

/**
 * The narrowest each Full-view column may be dragged (manual mode): its header label with
 * the active caret's room (`HEADER_CHROME_ACTIVE`) whether or not it's the sorted column, so a
 * re-sort never clips the label. The date also keeps its Sort by menu button and, when shown,
 * the fallback glyph; under `showExtensionInName` Name keeps both split triggers. Same
 * `HEADER_*` contract as `computeFullListColumnWidths`.
 */
export function computeFullListMinWidths(args: {
  dateColumn: DateColumn
  dateFallbackGlyph?: boolean
  showExtensionInName?: boolean
  extHeader?: string
  dateHeader?: string
}): ColumnMinWidths {
  const scale = getEffectiveScale()
  const measure = getMeasure() ?? ((text: string) => text.length * 7 * scale)
  const label = (text: string): number => Math.ceil(measure(text) + HEADER_CHROME_ACTIVE + MEASUREMENT_SAFETY_PAD)
  const ext = label(args.extHeader ?? tString('fileExplorer.columns.ext'))
  const name = label(tString('fileExplorer.columns.name')) + (args.showExtensionInName ? HEADER_SPLIT_GAP + ext : 0)
  return {
    name,
    git: Math.round(MIN_GIT_WIDTH * scale),
    ext,
    tags: label(tString('fileExplorer.columns.tags')),
    size: label(tString('fileExplorer.columns.size')),
    date:
      label(args.dateHeader ?? tString(headerLabelKey(args.dateColumn))) +
      HEADER_DATE_SORT_MENU_BUTTON +
      (args.dateFallbackGlyph === true ? HEADER_FALLBACK_GLYPH : 0),
    attributes: label(tString('fileExplorer.columns.attributes')),
  }
}

/**
 * The widest Name cell among `entries` (a border double-click fits Name to it): the text
 * the cell renders (`getNameColumnText`, the renderer's own), plus the status glyphs and
 * the tag cluster that ride after it. `0` when nothing can be measured.
 */
export function measureFullListNameWidth(args: {
  entries: FileEntry[]
  showExtensionInName: boolean
  showTags: boolean
  isRestricted?: (path: string) => boolean
  /** Whether a `..` row is on screen (its name is the two dots). */
  includeParentRow?: boolean
}): number {
  const measure = getMeasure()
  if (!measure) return 0
  let widest = args.includeParentRow === true ? measure('..') : 0
  for (const entry of args.entries) {
    let w = measure(getNameColumnText(entry.name, nameKindOf(entry), args.showExtensionInName))
    if (args.isRestricted?.(entry.path) === true) w += NAME_STATUS_GLYPH
    if (entry.inColdStorage === true) w += NAME_STATUS_GLYPH
    if (args.showTags) w += tagClusterWidthPx(coloredTagCount(entry.tags))
    if (w > widest) widest = w
  }
  return widest > 0 ? Math.ceil(widest + MEASUREMENT_SAFETY_PAD) : 0
}
