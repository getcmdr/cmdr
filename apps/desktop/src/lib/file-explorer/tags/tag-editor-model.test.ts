import { describe, expect, it } from 'vitest'
import type { TagsOnSelection } from '#lib/ipc/bindings.js'
import { setSystemTagColorNamesForTest } from '../selection/system-color-tags.svelte'
import {
  buildRows,
  canCreate,
  cycled,
  editsOf,
  exactRow,
  filterRows,
  itemsReached,
  pendingCounts,
  tagKey,
  withNewTag,
  type TagRow,
} from './tag-editor-model'

const selection: TagsOnSelection = {
  itemCount: 3,
  unreadable: 0,
  gone: 0,
  tags: [
    { name: 'Red', color: 6, count: 3 },
    { name: 'Project Alpha', color: 0, count: 2 },
    { name: 'Client review', color: 4, count: 1 },
  ],
}

const suggestions = [
  { name: 'project alpha', color: 0 },
  { name: 'Archive', color: 1 },
  { name: 'Invoices', color: 0 },
  { name: '  ', color: 0 },
]

function stage(rows: TagRow[], name: string, staged: TagRow['staged']): TagRow[] {
  return rows.map((row) => (row.name === name ? { ...row, staged } : row))
}

describe('tagKey', () => {
  it('folds case and Unicode form, like Finder', () => {
    expect(tagKey('Café')).toBe(tagKey('CAFÉ'))
    expect(tagKey('Straße')).toBe(tagKey('STRASSE'))
    expect(tagKey('Work ')).not.toBe(tagKey('Work'))
  })
})

describe('buildRows', () => {
  it("lists the selection's tags first with Finder's all-have state, then the rest once", () => {
    const rows = buildRows(selection, suggestions)
    expect(rows.map((r) => [r.name, r.initial])).toEqual([
      ['Red', 'all'],
      ['Project Alpha', 'some'],
      ['Client review', 'some'],
      ['Archive', 'none'],
      ['Invoices', 'none'],
    ])
  })

  it('lists a system color once, under the name the selection already carries', () => {
    setSystemTagColorNamesForTest([[], [], [], [], [], ['Red', 'Piros'], []])
    const rows = buildRows({ itemCount: 1, unreadable: 0, gone: 0, tags: [{ name: 'Piros', color: 6, count: 1 }] }, [
      { name: 'Red', color: 6 },
      { name: 'Orange', color: 7 },
    ])
    setSystemTagColorNamesForTest([])
    expect(rows.map((r) => r.name)).toEqual(['Piros', 'Orange'])
  })

  it('leaves items that are gone out of the all-have rule, as the write does', () => {
    const rows = buildRows({ itemCount: 3, unreadable: 0, gone: 1, tags: [{ name: 'Work', color: 0, count: 2 }] }, [])
    expect(rows[0].initial).toBe('all')
  })

  it('leaves unreadable items out of the all-have rule, as the write does', () => {
    const rows = buildRows({ itemCount: 3, unreadable: 1, gone: 0, tags: [{ name: 'Work', color: 0, count: 2 }] }, [])
    expect(rows[0].initial).toBe('all')
  })
})

describe('cycled', () => {
  it('takes a mixed tag to all, then none, then back as it was', () => {
    let row = buildRows(selection, [])[1]
    const seen: string[] = []
    for (let i = 0; i < 4; i++) {
      row = { ...row, staged: cycled(row) }
      seen.push(row.staged)
    }
    expect(seen).toEqual(['all', 'none', 'some', 'all'])
  })

  it('flips a tag every item has, or none has', () => {
    const red = buildRows(selection, [])[0]
    expect(cycled(red)).toBe('none')
    expect(cycled({ ...red, staged: 'none' })).toBe('all')
  })
})

describe('typing', () => {
  const rows = buildRows(selection, suggestions)

  it('filters by any part of the name, the ones starting with it first', () => {
    expect(filterRows(rows, 'i').map((r) => r.name)).toEqual(['Invoices', 'Client review', 'Archive'])
    expect(filterRows(rows, '').length).toBe(rows.length)
  })

  it('matches an existing tag in another spelling instead of making a near-duplicate', () => {
    expect(exactRow(rows, ' PROJECT ALPHA ')?.name).toBe('Project Alpha')
    expect(canCreate(rows, 'project alpha')).toBe(false)
    expect(canCreate(rows, 'Project Beta')).toBe(true)
    expect(canCreate(rows, '   ')).toBe(false)
  })
})

describe('applying', () => {
  it('sends an add for each tag staged on, a remove for each staged off, nothing for the rest', () => {
    let rows = buildRows(selection, suggestions)
    rows = stage(rows, 'Client review', 'all')
    rows = stage(rows, 'Project Alpha', 'none')
    rows = withNewTag(rows, ' Project Beta ', 3)
    expect(editsOf(rows)).toEqual([
      { kind: 'add', name: 'Project Beta', color: 3 },
      { kind: 'remove', name: 'Project Alpha' },
      { kind: 'add', name: 'Client review', color: 4 },
    ])
    expect(pendingCounts(rows)).toEqual({ adds: 2, removes: 1 })
  })

  it('says how many items each staged row reaches', () => {
    const rows = buildRows(selection, [])
    expect(itemsReached({ ...rows[2], staged: 'all' }, 3)).toBe(2)
    expect(itemsReached({ ...rows[1], staged: 'none' }, 3)).toBe(2)
  })
})
