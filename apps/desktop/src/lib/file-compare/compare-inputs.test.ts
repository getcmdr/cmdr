import { describe, expect, it } from 'vitest'
import { resolveCompareInputs, type CompareCandidate } from './compare-inputs'

function file(name: string, volumeId = 'root'): CompareCandidate {
  return { path: `/test/${name}`, name, isDirectory: false, volumeId }
}
const folder: CompareCandidate = { path: '/test/dir', name: 'dir', isDirectory: true, volumeId: 'root' }
const parent: CompareCandidate = { path: '/test', name: '..', isDirectory: true, volumeId: 'root' }

describe('selection mode', () => {
  it('compares two selected files in selection order, whatever the cursors say', () => {
    const result = resolveCompareInputs({
      focusedSelected: [file('a.txt'), file('b.txt', 'vol-2')],
      leftCursor: file('x.txt'),
      rightCursor: file('y.txt'),
    })
    expect(result).toEqual({
      left: { path: '/test/a.txt', volumeId: 'root' },
      right: { path: '/test/b.txt', volumeId: 'vol-2' },
    })
  })

  it('wins over cursors that point at folders', () => {
    const result = resolveCompareInputs({
      focusedSelected: [file('a.txt'), file('b.txt')],
      leftCursor: folder,
      rightCursor: null,
    })
    expect('left' in result).toBe(true)
  })

  it('refuses more than two selected files', () => {
    const result = resolveCompareInputs({
      focusedSelected: [file('a'), file('b'), file('c')],
      leftCursor: file('x'),
      rightCursor: file('y'),
    })
    expect(result).toEqual({ refuse: 'tooMany' })
  })

  it('refuses a selection that includes a folder', () => {
    expect(resolveCompareInputs({ focusedSelected: [file('a'), folder], leftCursor: null, rightCursor: null })).toEqual(
      { refuse: 'directory' },
    )
  })

  it('refuses a selection that includes the parent row', () => {
    expect(resolveCompareInputs({ focusedSelected: [parent, file('a')], leftCursor: null, rightCursor: null })).toEqual(
      { refuse: 'directory' },
    )
  })

  it('falls back to the cursors when only one file is selected', () => {
    const result = resolveCompareInputs({
      focusedSelected: [file('a.txt')],
      leftCursor: file('x.txt'),
      rightCursor: file('y.txt'),
    })
    expect(result).toEqual({
      left: { path: '/test/x.txt', volumeId: 'root' },
      right: { path: '/test/y.txt', volumeId: 'root' },
    })
  })
})

describe('cursor mode', () => {
  it('compares the cursor file in each pane, left first', () => {
    const result = resolveCompareInputs({
      focusedSelected: [],
      leftCursor: file('l.txt', 'vol-l'),
      rightCursor: file('r.txt', 'vol-r'),
    })
    expect(result).toEqual({
      left: { path: '/test/l.txt', volumeId: 'vol-l' },
      right: { path: '/test/r.txt', volumeId: 'vol-r' },
    })
  })

  it.each([
    ['no left cursor', null, file('r')],
    ['no right cursor', file('l'), null],
    ['no cursors', null, null],
  ])('needs two files with %s', (_label, leftCursor, rightCursor) => {
    expect(resolveCompareInputs({ focusedSelected: [], leftCursor, rightCursor })).toEqual({
      refuse: 'needsTwoFiles',
    })
  })

  it.each([
    ['a folder on the left', folder, file('r')],
    ['a folder on the right', file('l'), folder],
    ['the parent row on the left', parent, file('r')],
    ['the parent row on the right', file('l'), parent],
  ])('refuses %s', (_label, leftCursor, rightCursor) => {
    expect(resolveCompareInputs({ focusedSelected: [], leftCursor, rightCursor })).toEqual({ refuse: 'directory' })
  })
})
