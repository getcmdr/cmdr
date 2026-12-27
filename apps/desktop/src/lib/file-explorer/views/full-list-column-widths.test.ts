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
  withLegacyTracks,
  scrollLeftToShowBorder,
} from './full-list-column-widths'
import type { ColumnId } from './full-list-column-model'

const auto = { ext: 40, size: 70, date: 95, git: 28, tags: 60, attributes: 80 }
const present = (...columns: ColumnId[]): ReadonlySet<ColumnId> => new Set(columns)
const allPresent = present('ext', 'size', 'date')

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

  it('reads a file with the newer tracks, ignoring unknown keys', () => {
    const raw = {
      mode: 'manual',
      widths: { name: 300, ext: 40, size: 70, date: 95, tags: 120, attributes: 90, future: 50 },
    }
    expect(parseColumnWidthsState(raw)).toEqual({
      mode: 'manual',
      widths: { name: 300, ext: 40, size: 70, date: 95, tags: 120, attributes: 90 },
    })
  })

  it('reads a name-only layout as manual: the other tracks render at their auto widths', () => {
    expect(parseColumnWidthsState({ mode: 'manual', widths: { name: 300 } })).toEqual({
      mode: 'manual',
      widths: { name: 300 },
    })
    expect(parseColumnWidthsState({ mode: 'manual', widths: { name: 300, ext: 40, size: 70 } })).toEqual({
      mode: 'manual',
      widths: { name: 300, ext: 40, size: 70 },
    })
  })

  it('falls back to auto on anything malformed, never dropping the tab', () => {
    expect(parseColumnWidthsState({ mode: 'manual' })).toEqual({ mode: 'auto' })
    expect(parseColumnWidthsState({ mode: 'manual', widths: { ext: 40, size: 70, date: 95 } })).toEqual({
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
      present: present('git', 'size'),
      auto,
    })
    expect(layout.gridTemplate).toBe('16px 1fr 28px 70px')
    expect(layout.tracks.map((t) => t.column)).toEqual(['name', 'git', 'size'])
  })

  it('manual gives every track its fixed width, Name included, leaving spare room after the last column', () => {
    const manual = { name: 150, ext: 50, size: 80, date: 100 }
    const layout = layoutColumns({ rowAreaWidth: 600, iconWidth: 16, present: allPresent, auto, manual })
    expect(layout.gridTemplate).toBe('16px 150px 50px 80px 100px')
    // The pane has 298 px for Name; Name stays at 150 and the rest sits empty on the right.
    expect(layout.tracks[0]).toEqual({ column: 'name', width: 150 })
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
    const withGit = present('git', 'ext', 'size', 'date')
    const manual = { name: 150, ext: 50, size: 80, date: 100 }
    expect(layoutColumns({ rowAreaWidth: 600, iconWidth: 16, present: withGit, auto, manual }).gridTemplate).toBe(
      '16px 150px 28px 50px 80px 100px',
    )
    expect(
      layoutColumns({ rowAreaWidth: 600, iconWidth: 16, present: withGit, auto, manual: { ...manual, git: 40 } })
        .gridTemplate,
    ).toBe('16px 150px 40px 50px 80px 100px')
  })

  it('lays the tracks after Name out in the tab’s order, Name always first', () => {
    const order = ['date', 'size', 'git', 'ext', 'tags', 'attributes'] as const
    const layout = layoutColumns({ rowAreaWidth: 500, iconWidth: 16, present: allPresent, auto, order })
    expect(layout.gridTemplate).toBe('16px 1fr 95px 70px 40px')
    expect(layout.tracks.map((t) => t.column)).toEqual(['name', 'date', 'size', 'ext'])
  })

  it('unmeasured auto gives Name 0', () => {
    expect(layoutColumns({ rowAreaWidth: 0, iconWidth: 16, present: allPresent, auto }).tracks[0].width).toBe(0)
  })
})

describe('columnBorders', () => {
  it('follows a fixed manual Name in a wide pane, the last handle at the date’s right edge', () => {
    const manual = { name: 150, ext: 50, size: 80, date: 100 }
    const layout = layoutColumns({ rowAreaWidth: 600, iconWidth: 16, present: allPresent, auto, manual })
    // 36 + 150 = 186, gap centre 190; the date ends at 36 + 150 + 8 + 50 + 8 + 80 + 8 + 100 = 440
    expect(columnBorders(layout, 16)).toEqual([
      { column: 'name', x: 190 },
      { column: 'ext', x: 248 },
      { column: 'size', x: 336 },
      { column: 'date', x: 444 },
    ])
  })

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

  it('lays out exactly as auto did, so unticking Auto or a first drag moves no border', () => {
    const autoLayout = layoutColumns({ rowAreaWidth: 500, iconWidth: 16, present: allPresent, auto })
    const manual = seedManualWidths(autoLayout, auto)
    const manualLayout = layoutColumns({ rowAreaWidth: 500, iconWidth: 16, present: allPresent, auto, manual })
    expect(manualLayout.gridTemplate).toBe('16px 223px 40px 70px 95px')
    expect(columnBorders(manualLayout, 16)).toEqual(columnBorders(autoLayout, 16))
    // The row fills the pane exactly: no sideways scroll, no empty strip.
    expect(manualLayout.contentWidth).toBe(500)
  })

  it('never seeds a zero-width Name, which would vanish and not survive a reload', () => {
    const layout = layoutColumns({ rowAreaWidth: 0, iconWidth: 16, present: allPresent, auto })
    const seeded = seedManualWidths(layout, auto)
    expect(seeded.name).toBe(1)
    expect(parseColumnWidthsState({ mode: 'manual', widths: seeded })).toEqual({ mode: 'manual', widths: seeded })
  })

  it('uses the auto width for a track not drawn right now', () => {
    const layout = layoutColumns({
      rowAreaWidth: 500,
      iconWidth: 16,
      present: present('git', 'size'),
      auto,
    })
    expect(seedManualWidths(layout, auto)).toMatchObject({ ext: 40, date: 95, git: 28 })
  })

  it('always writes Ext, Size, and the date, so a build from before toggleable columns keeps the layout', () => {
    const layout = layoutColumns({ rowAreaWidth: 500, iconWidth: 16, present: present('tags'), auto })
    const seeded = seedManualWidths(layout, auto)
    expect(seeded).toEqual({ name: seeded.name, tags: 60, ext: 40, size: 70, date: 95 })
    // A hidden Attributes track stays unset: it renders at its auto width when it shows.
    expect(seeded.attributes).toBeUndefined()
  })
})

describe('withLegacyTracks', () => {
  it('fills Ext, Size, and the date from auto, keeping what’s set', () => {
    expect(withLegacyTracks({ name: 300, size: 55, tags: 90 }, auto)).toEqual({
      name: 300,
      ext: 40,
      size: 55,
      date: 95,
      tags: 90,
    })
  })

  // Under "Show extension in name" auto measures Ext at 0, and a build from before toggleable
  // columns reads a manual layout with a non-positive Ext as auto, dropping every width.
  it('never writes a legacy track a pre-toggle build would refuse (Ext measured at 0)', () => {
    const seeded = withLegacyTracks({ name: 300 }, { ...auto, ext: 0 })
    expect(seeded.ext).toBeGreaterThan(0)
  })
})

describe('layoutColumns with each visibility', () => {
  const combos: ColumnId[][] = [
    [],
    ['tags'],
    ['size'],
    ['date'],
    ['attributes'],
    ['tags', 'size', 'date', 'attributes'],
    ['tags', 'attributes'],
  ]
  for (const columns of combos) {
    it(`lays out ${columns.join(', ') || 'Name alone'} in column order`, () => {
      // Insertion order mustn't matter: the registry orders the tracks.
      const layout = layoutColumns({
        rowAreaWidth: 900,
        iconWidth: 16,
        present: present(...[...columns].reverse()),
        auto,
      })
      const order: ColumnId[] = ['tags', 'size', 'date', 'attributes']
      expect(layout.tracks.map((t) => t.column)).toEqual(['name', ...order.filter((c) => columns.includes(c))])
      expect(layout.gridTemplate.split(' ')).toHaveLength(2 + columns.length)
    })
  }

  it('renders a track a manual layout never sized at its auto width', () => {
    const manual = { name: 150, ext: 50, size: 80, date: 100 }
    const layout = layoutColumns({
      rowAreaWidth: 600,
      iconWidth: 16,
      present: present('ext', 'tags', 'size', 'date', 'attributes'),
      auto,
      manual,
    })
    expect(layout.gridTemplate).toBe('16px 150px 50px 60px 80px 100px 80px')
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

describe('scrollLeftToShowBorder', () => {
  const at = (x: number, scrollLeft: number) => scrollLeftToShowBorder({ x, scrollLeft, viewportWidth: 250 })

  it('leaves a border in view alone, and moves no further than it takes', () => {
    expect(at(100, 0)).toBe(0)
    expect(at(400, 200)).toBe(200)
    expect(at(400, 0)).toBe(162)
    expect(at(100, 300)).toBe(88)
    expect(at(5, 300)).toBe(0)
  })
})
