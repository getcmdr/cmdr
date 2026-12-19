/**
 * The per-tab Full-view column widths (#804): persistence defaults, scale
 * conversion, the auto and manual grids, handle positions, seeding, and drag math.
 */
import { describe, it, expect } from 'vitest'
import {
  autoColumnWidths,
  clampColumnWidth,
  columnBorders,
  copyColumnWidthsState,
  dragColumnWidth,
  layoutColumns,
  MAX_COLUMN_WIDTH,
  parseColumnWidthsState,
  renderedWidths,
  seedManualWidths,
  storedWidths,
  withColumnWidth,
} from './full-list-column-widths'

const auto = { ext: 40, size: 70, date: 95, git: 28 }
const allPresent = { git: false, ext: true, size: true, date: true }

describe('parseColumnWidthsState', () => {
  it('reads an older tab with no field as auto', () => {
    expect(parseColumnWidthsState(undefined)).toEqual({ mode: 'auto' })
    expect(parseColumnWidthsState(null)).toEqual({ mode: 'auto' })
  })

  it('keeps a well-formed manual layout, git included when present', () => {
    const raw = { mode: 'manual', widths: { name: 300, ext: 40, size: 70, date: 95, git: 30 } }
    expect(parseColumnWidthsState(raw)).toEqual(raw)
    const noGit = { mode: 'manual', widths: { name: 300, ext: 40, size: 70, date: 95 } }
    expect(parseColumnWidthsState(noGit)).toEqual(noGit)
  })

  it('falls back to auto on anything malformed, never dropping the tab', () => {
    expect(parseColumnWidthsState({ mode: 'manual' })).toEqual({ mode: 'auto' })
    expect(parseColumnWidthsState({ mode: 'manual', widths: { name: 300, ext: 40, size: 70 } })).toEqual({
      mode: 'auto',
    })
    expect(parseColumnWidthsState({ mode: 'manual', widths: { name: -1, ext: 40, size: 70, date: 95 } })).toEqual({
      mode: 'auto',
    })
    expect(parseColumnWidthsState({ mode: 'manual', widths: { name: Infinity, ext: 40, size: 70, date: 95 } })).toEqual(
      { mode: 'auto' },
    )
    expect(parseColumnWidthsState({ mode: 'weird' })).toEqual({ mode: 'auto' })
    expect(parseColumnWidthsState('manual')).toEqual({ mode: 'auto' })
  })

  it('drops a bad git width but keeps the rest', () => {
    const raw = { mode: 'manual', widths: { name: 300, ext: 40, size: 70, date: 95, git: 'x' } }
    expect(parseColumnWidthsState(raw)).toEqual({ mode: 'manual', widths: { name: 300, ext: 40, size: 70, date: 95 } })
  })
})

describe('copyColumnWidthsState', () => {
  it('copies without sharing the widths object', () => {
    const original = { mode: 'manual' as const, widths: { name: 300, ext: 40, size: 70, date: 95 } }
    const copy = copyColumnWidthsState(original)
    expect(copy).toEqual(original)
    if (copy.mode === 'manual') copy.widths.name = 1
    expect(original.widths.name).toBe(300)
  })

  it('hands out a fresh auto object each time', () => {
    const a = autoColumnWidths()
    expect(copyColumnWidthsState(a)).not.toBe(a)
  })
})

describe('scale conversion', () => {
  it('stores at scale 1 and renders at the effective scale, keeping proportions', () => {
    const rendered = { name: 450, ext: 60, size: 105, date: 150, git: 42 }
    const stored = storedWidths(rendered, 1.5)
    expect(stored).toEqual({ name: 300, ext: 40, size: 70, date: 100, git: 28 })
    expect(renderedWidths(stored, 1.5)).toEqual(rendered)
    expect(renderedWidths(stored, 1)).toEqual(stored)
  })

  it('rounds to a tenth of a pixel', () => {
    expect(storedWidths({ name: 100, ext: 10, size: 10, date: 10 }, 3).name).toBe(33.3)
  })

  it('treats a zero scale as 1', () => {
    expect(storedWidths({ name: 100, ext: 10, size: 10, date: 10 }, 0).name).toBe(100)
  })
})

describe('layoutColumns', () => {
  it('auto keeps today’s template with Name 1fr and resolves Name’s width', () => {
    const layout = layoutColumns({ rowAreaWidth: 500, iconWidth: 16, present: allPresent, auto })
    expect(layout.gridTemplate).toBe('16px 1fr 40px 70px 95px')
    // 500 - chrome 24 - (icon 16 + 8) - (40 + 8) - (70 + 8) - (95 + 8) = 223
    expect(layout.tracks).toEqual([
      { column: 'name', width: 223 },
      { column: 'ext', width: 40 },
      { column: 'size', width: 70 },
      { column: 'date', width: 95 },
    ])
    expect(layout.contentWidth).toBeUndefined()
  })

  it('auto leaves absent tracks out, the Git track in when present', () => {
    const layout = layoutColumns({
      rowAreaWidth: 500,
      iconWidth: 16,
      present: { git: true, ext: false, size: true, date: false },
      auto,
    })
    expect(layout.gridTemplate).toBe('16px 1fr 28px 70px')
    expect(layout.tracks.map((t) => t.column)).toEqual(['name', 'git', 'size'])
  })

  it('manual gives every track its width and Name a minmax that absorbs spare room', () => {
    const manual = { name: 150, ext: 50, size: 80, date: 100 }
    const layout = layoutColumns({ rowAreaWidth: 600, iconWidth: 16, present: allPresent, auto, manual })
    expect(layout.gridTemplate).toBe('16px minmax(150px, 1fr) 50px 80px 100px')
    // available = 600 - 24 - 24 - 58 - 88 - 108 = 298, wider than 150
    expect(layout.tracks[0]).toEqual({ column: 'name', width: 298 })
    // 24 + 24 + 58 + 88 + 108 + 150
    expect(layout.contentWidth).toBe(452)
  })

  it('manual overflows a narrow pane rather than shrinking Name', () => {
    const manual = { name: 400, ext: 50, size: 80, date: 100 }
    const layout = layoutColumns({ rowAreaWidth: 300, iconWidth: 16, present: allPresent, auto, manual })
    expect(layout.tracks[0].width).toBe(400)
    expect(layout.contentWidth).toBe(702)
  })

  it('manual falls back to the auto Git width until the user sizes it', () => {
    const present = { ...allPresent, git: true }
    const manual = { name: 150, ext: 50, size: 80, date: 100 }
    expect(layoutColumns({ rowAreaWidth: 600, iconWidth: 16, present, auto, manual }).gridTemplate).toBe(
      '16px minmax(150px, 1fr) 28px 50px 80px 100px',
    )
    expect(
      layoutColumns({ rowAreaWidth: 600, iconWidth: 16, present, auto, manual: { ...manual, git: 40 } }).gridTemplate,
    ).toBe('16px minmax(150px, 1fr) 40px 50px 80px 100px')
  })

  it('unmeasured auto gives Name 0', () => {
    expect(layoutColumns({ rowAreaWidth: 0, iconWidth: 16, present: allPresent, auto }).tracks[0].width).toBe(0)
  })
})

describe('columnBorders', () => {
  it('centres each handle in the gap after its column', () => {
    const layout = layoutColumns({ rowAreaWidth: 500, iconWidth: 16, present: allPresent, auto })
    // left chrome 12 + icon 16 + gap 8 = 36; name ends at 259, gap centre 263
    expect(columnBorders(layout, 16)).toEqual([
      { column: 'name', x: 263 },
      { column: 'ext', x: 311 },
      { column: 'size', x: 389 },
      { column: 'date', x: 492 },
    ])
  })
})

describe('seedManualWidths', () => {
  it('copies what’s rendered, Name included, so nothing jumps', () => {
    const layout = layoutColumns({ rowAreaWidth: 500, iconWidth: 16, present: allPresent, auto })
    expect(seedManualWidths(layout, auto)).toEqual({ name: 223, ext: 40, size: 70, date: 95 })
  })

  it('uses the auto width for a track not drawn right now', () => {
    const layout = layoutColumns({
      rowAreaWidth: 500,
      iconWidth: 16,
      present: { git: true, ext: false, size: true, date: false },
      auto,
    })
    expect(seedManualWidths(layout, auto)).toMatchObject({ ext: 40, date: 95, git: 28 })
  })
})

describe('resizing', () => {
  it('clamps into [min, max] in whole px', () => {
    expect(clampColumnWidth(10, 30)).toBe(30)
    expect(clampColumnWidth(99.6, 30)).toBe(100)
    expect(clampColumnWidth(1e9, 30)).toBe(MAX_COLUMN_WIDTH)
  })

  it('sets one column, leaving the rest', () => {
    const widths = { name: 200, ext: 40, size: 70, date: 95 }
    expect(withColumnWidth(widths, 'size', 20, 35)).toEqual({ ...widths, size: 35 })
    expect(withColumnWidth(widths, 'git', 50, 20)).toEqual({ ...widths, git: 50 })
  })

  it('ignores travel under the click threshold, so a sloppy click never resizes', () => {
    expect(dragColumnWidth({ startWidth: 100, startX: 50, x: 52, min: 20 })).toBeNull()
    expect(dragColumnWidth({ startWidth: 100, startX: 50, x: 80, min: 20 })).toBe(130)
    expect(dragColumnWidth({ startWidth: 100, startX: 50, x: -200, min: 20 })).toBe(20)
  })
})
