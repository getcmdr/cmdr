import { describe, expect, it } from 'vitest'
import { formatNameFilter, parseNameFilter, sameNameFilter } from './name-filter'

describe('parseNameFilter', () => {
  it('reads the house syntax: commas between patterns, ! to leave names out', () => {
    expect(parseNameFilter('*.jpg, *.png, !*.tmp')).toEqual({ include: ['*.jpg', '*.png'], exclude: ['*.tmp'] })
  })

  it('takes ; as a separator too, and mixes both', () => {
    expect(parseNameFilter('*.txt;*.md, !*.bak;!~*')).toEqual({ include: ['*.txt', '*.md'], exclude: ['*.bak', '~*'] })
  })

  it('keeps spaces inside a pattern and trims them around it', () => {
    expect(parseNameFilter('  My photo*.jpg ,! old draft* ')).toEqual({
      include: ['My photo*.jpg'],
      exclude: ['old draft*'],
    })
  })

  it('keeps a quoted pattern whole, separators and a leading ! included', () => {
    expect(parseNameFilter('"Draft, final*", "!important.txt", !"a;b"')).toEqual({
      include: ['Draft, final*', '!important.txt'],
      exclude: ['a;b'],
    })
  })

  it('an empty field, stray separators, or a lone ! filters nothing', () => {
    expect(parseNameFilter('')).toEqual({ include: [], exclude: [] })
    expect(parseNameFilter(' ,; , ')).toEqual({ include: [], exclude: [] })
    expect(parseNameFilter('!')).toEqual({ include: [], exclude: [] })
  })

  it('takes an exclude-only filter', () => {
    expect(parseNameFilter('!*.tmp, !~*')).toEqual({ include: [], exclude: ['*.tmp', '~*'] })
  })
})

describe('formatNameFilter', () => {
  it('round-trips the parse', () => {
    for (const text of ['*.jpg, *.png, !*.tmp', '!*.tmp', '*.*', '"Draft, final*", !"a;b"', '"!important.txt"']) {
      expect(formatNameFilter(parseNameFilter(text))).toBe(text)
    }
  })

  it('writes a saved preset in the house syntax', () => {
    expect(formatNameFilter({ include: ['*.txt', '*.md'], exclude: ['*.bak'] })).toBe('*.txt, *.md, !*.bak')
  })

  it('writes nothing for no filter', () => {
    expect(formatNameFilter(undefined)).toBe('')
  })
})

describe('sameNameFilter', () => {
  it('compares patterns in order', () => {
    expect(sameNameFilter({ include: ['a'] }, { include: ['a'], exclude: [] })).toBe(true)
    expect(sameNameFilter({ include: ['a', 'b'] }, { include: ['b', 'a'] })).toBe(false)
  })
})
