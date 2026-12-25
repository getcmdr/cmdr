/** "Filter by tag…"'s rows and the pattern a pick writes. */
import { describe, expect, it } from 'vitest'
import type { ListingTag } from '#lib/ipc/bindings.js'
import { clearPicks, tagFilterRows, togglePick } from './tag-filter-model'

const tag = (name: string, color = 0, count = 1): ListingTag => ({ name, color, count })
const KNOWN = [
  tag('To do', 3),
  tag('Gray', 1),
  tag('archive'),
  tag('Red', 6, 4),
  tag('Blue', 4),
  tag('Orange', 7),
  tag('Green', 2),
  tag('Purple', 3),
  tag('Yellow', 5),
  tag('Bills', 6),
]

function row(rows: ReturnType<typeof tagFilterRows>, name: string) {
  const found = rows.find((r) => r.name === name)
  if (!found) throw new Error(`no ${name} row`)
  return found
}

describe('tagFilterRows', () => {
  it("lists the colors in Finder's order, then every other tag from A to Z", () => {
    expect(tagFilterRows(KNOWN, [], []).map((r) => r.name)).toEqual([
      'Red',
      'Orange',
      'Yellow',
      'Green',
      'Blue',
      'Purple',
      'Gray',
      'archive',
      'Bills',
      'To do',
    ])
  })

  it('checks the tags that filter', () => {
    const picked = tagFilterRows(KNOWN, [], ['red', 'to do']).filter((r) => r.isPicked)
    expect(picked.map((r) => r.name)).toEqual(['Red', 'To do'])
  })

  it('keeps a picked tag its last file lost, with no items, and only a picked one', () => {
    const rows = tagFilterRows([tag('Blue', 4)], [tag('Red', 6, 1), tag('Old')], ['red'])
    expect(rows.map((r) => [r.name, r.count, r.isPicked])).toEqual([
      ['Red', 0, true],
      ['Blue', 1, false],
    ])
  })
})

describe('a pick', () => {
  it('writes the tag before the name, and takes it out again', () => {
    const before = tagFilterRows(KNOWN, [], [])
    const red = togglePick('report', before, row(before, 'Red'))
    expect(red).toBe('tag:red report')

    const withRed = tagFilterRows(KNOWN, [], ['red'])
    const both = togglePick(red, withRed, row(withRed, 'To do'))
    expect(both).toBe('tag:red,"To do" report')

    const withBoth = tagFilterRows(KNOWN, [], ['red', 'to do'])
    expect(togglePick(both, withBoth, row(withBoth, 'Red'))).toBe('tag:"To do" report')
    expect(clearPicks(both)).toBe('report')
  })

  it('drops what the pattern names that filters nothing', () => {
    const rows = tagFilterRows(KNOWN, [], ['blue'])
    expect(togglePick('tag:re,blue', rows, row(rows, 'Red'))).toBe('tag:blue,red ')
  })
})
