/**
 * The Full-view column registry: the persisted visibility set (old files, bad files,
 * newer files, all off) and what each column's header sorts by.
 */
import { describe, it, expect } from 'vitest'
import {
  COLUMN_ORDER,
  DEFAULT_COLUMN_ORDER,
  DEFAULT_VISIBLE,
  FIT_DROP_ORDER,
  moveColumnAmong,
  orderedColumns,
  parseColumnOrder,
  parseVisibleColumns,
  renameSlotCovers,
  serializeVisibleColumns,
  TOGGLEABLE_COLUMNS,
  withColumnVisible,
} from './full-list-column-model'

describe('parseVisibleColumns', () => {
  it('reads a tab saved before the field as Size and Date', () => {
    expect([...parseVisibleColumns(undefined)].sort()).toEqual(['date', 'size'])
  })

  it('reads anything malformed as the default, never sharing the default set', () => {
    for (const raw of [null, 'size', 42, { size: true }]) {
      const parsed = parseVisibleColumns(raw)
      expect([...parsed].sort()).toEqual(['date', 'size'])
      expect(parsed).not.toBe(DEFAULT_VISIBLE)
    }
  })

  it('drops unknown ids, like a column from a newer build or Ext and Git', () => {
    expect([...parseVisibleColumns(['tags', 'future', 'ext', 'git', 7, 'attributes'])]).toEqual(['tags', 'attributes'])
  })

  it('keeps an empty array as all off', () => {
    expect(parseVisibleColumns([]).size).toBe(0)
  })
})

describe('serializeVisibleColumns', () => {
  it('writes menu order whatever the insertion order, so the JSON stays stable', () => {
    expect(serializeVisibleColumns(new Set(['attributes', 'size', 'tags']))).toEqual(['tags', 'size', 'attributes'])
  })

  it('round-trips through the parse', () => {
    const all = new Set(TOGGLEABLE_COLUMNS)
    expect(parseVisibleColumns(serializeVisibleColumns(all))).toEqual(all)
  })
})

describe('withColumnVisible', () => {
  it('returns a new set, leaving the old one alone', () => {
    const next = withColumnVisible(DEFAULT_VISIBLE, 'tags', true)
    expect([...next].sort()).toEqual(['date', 'size', 'tags'])
    expect([...DEFAULT_VISIBLE].sort()).toEqual(['date', 'size'])
    expect([...withColumnVisible(next, 'size', false)].sort()).toEqual(['date', 'tags'])
  })
})

describe('the registry', () => {
  it('orders Tags after Ext and Attributes last', () => {
    expect(COLUMN_ORDER).toEqual(['name', 'git', 'ext', 'tags', 'size', 'date', 'attributes'])
  })

  it('drops only droppable columns, never Name, Git, or Size', () => {
    expect(FIT_DROP_ORDER).toEqual(['attributes', 'tags', 'date', 'ext'])
  })
})

describe('parseColumnOrder', () => {
  it('reads a tab saved before reordering as the default order, Name excluded', () => {
    expect(parseColumnOrder(undefined)).toEqual(['git', 'ext', 'tags', 'size', 'date', 'attributes'])
    expect(DEFAULT_COLUMN_ORDER).toEqual(COLUMN_ORDER.filter((c) => c !== 'name'))
  })

  it('reads anything malformed as the default, never sharing the default array', () => {
    for (const raw of [null, 'size', 42, { size: 1 }]) {
      const parsed = parseColumnOrder(raw)
      expect(parsed).toEqual([...DEFAULT_COLUMN_ORDER])
      expect(parsed).not.toBe(DEFAULT_COLUMN_ORDER)
    }
  })

  it('keeps a full custom order as is', () => {
    const custom = ['size', 'date', 'git', 'attributes', 'tags', 'ext']
    expect(parseColumnOrder(custom)).toEqual(custom)
  })

  it('drops unknown ids, Name, and repeats', () => {
    const raw = ['date', 'name', 'future', 'date', 7, 'size', 'git', 'ext', 'tags', 'attributes']
    expect(parseColumnOrder(raw)).toEqual(['date', 'size', 'git', 'ext', 'tags', 'attributes'])
  })

  it('puts a missing column right after its nearest default predecessor', () => {
    // Tags (default after Ext) comes back after Ext; Git (default first) goes to the front.
    const parsed = parseColumnOrder(['size', 'ext', 'date', 'attributes'])
    expect(parsed).toEqual(['git', 'size', 'ext', 'tags', 'date', 'attributes'])
  })
})

describe('moveColumnAmong', () => {
  const order = ['git', 'ext', 'tags', 'size', 'date', 'attributes'] as const

  it('moves a shown column left past its shown neighbor, stepping over a hidden one', () => {
    // Tags is hidden: Size moving one step left lands before Ext, and Tags stays after Ext.
    const shown = ['ext', 'size', 'date'] as const
    expect(moveColumnAmong(order, shown, 'size', 0)).toEqual(['git', 'size', 'ext', 'tags', 'date', 'attributes'])
  })

  it('moves to the end of the shown columns, right after the last shown one', () => {
    const shown = ['ext', 'size', 'date'] as const
    expect(moveColumnAmong(order, shown, 'ext', 2)).toEqual(['git', 'tags', 'size', 'date', 'ext', 'attributes'])
  })

  it('clamps an index past either end and leaves a lone column alone', () => {
    const shown = ['size', 'date'] as const
    expect(moveColumnAmong(order, shown, 'date', -3)).toEqual(['git', 'ext', 'tags', 'date', 'size', 'attributes'])
    expect(moveColumnAmong(order, ['size'], 'size', 1)).toEqual([...order])
  })

  it('never changes the order it was given', () => {
    const mine = [...order]
    moveColumnAmong(mine, ['ext', 'size'], 'size', 0)
    expect(mine).toEqual([...order])
  })
})

describe('renameSlotCovers', () => {
  it('spans Git and Ext while they sit right after Name, as before reordering', () => {
    expect(renameSlotCovers(['git', 'ext', 'size', 'date'])).toEqual(['git', 'ext'])
    expect(renameSlotCovers(['ext', 'git', 'size'])).toEqual(['ext', 'git'])
  })

  it('stops at the first other column, so a moved-away Ext keeps its cell', () => {
    expect(renameSlotCovers(['git', 'size', 'ext'])).toEqual(['git'])
    expect(renameSlotCovers(['size', 'ext'])).toEqual([])
    expect(renameSlotCovers([])).toEqual([])
  })
})

describe('orderedColumns', () => {
  it('lists the shown columns in the tab’s order, without Name', () => {
    const order = ['size', 'date', 'git', 'ext', 'tags', 'attributes'] as const
    expect(orderedColumns(order, new Set(['name', 'ext', 'size'] as const))).toEqual(['size', 'ext'])
  })
})
