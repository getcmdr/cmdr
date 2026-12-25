/** The quick filter's grammar: what each typed form asks for, and what the popover writes back. */
import { describe, it, expect } from 'vitest'
import {
  namedTags,
  parseFilter,
  splitTagsAndName,
  toPaneFilter,
  withTags,
  writeTags,
  type WritableTag,
} from './tag-filter-grammar'

const red: WritableTag = { name: 'Red', isColor: true }
const blue: WritableTag = { name: 'Blue', isColor: true }
const toDo: WritableTag = { name: 'To do', isColor: false }

describe('toPaneFilter', () => {
  it.each([
    // [typed, name, tags, fallback]
    ['report', 'report', [], null],
    ['*.pdf  x', '*.pdf  x', [], null],
    ['t', 't', [], ''],
    ['ta', 'ta', [], ''],
    ['TAG', 'TAG', [], ''],
    ['report ta', 'report ta', [], 'report'],
    ['report', 'report', [], null],
    ['stag', 'stag', [], null],
    ['tag ', 'tag ', [], null],
    ['tag:', '', [], null],
    ['tag:re', '', ['re'], null],
    ['tag:red', '', ['red'], null],
    ['TAG:Red', '', ['Red'], null],
    ['tag:red,blue', '', ['red', 'blue'], null],
    ['tag:red tag:blue', '', ['red', 'blue'], null],
    ['tag:red,', '', ['red'], null],
    ['tag:red report', 'report', ['red'], null],
    ['report tag:red', 'report', ['red'], null],
    ['a tag:red  b', 'a b', ['red'], null],
    ['tag:red ta', 'ta', ['red'], ''],
    ['tag:red x tag', 'x tag', ['red'], 'x'],
    ['tag:"To', '', [], null],
    ['tag:"To ta', '', [], null],
    ['tag:"To do"', '', ['To do'], null],
    ['tag:"to do",red', '', ['to do', 'red'], null],
    ['tag:"a, b" c', 'c', ['a, b'], null],
    ['tag:"say ""hi"""', '', ['say "hi"'], null],
    ['my tag:"x y', 'my', [], null],
    ['"quoted name"', '"quoted name"', [], null],
  ])('%s', (pattern, name, tags, nameFallback) => {
    expect(toPaneFilter(pattern, true)).toEqual({ name, tags, nameFallback })
  })

  it('takes `tag:` as plain text on a drive without tags', () => {
    expect(toPaneFilter('tag:red ta', false)).toEqual({ name: 'tag:red ta', tags: [], nameFallback: null })
  })
})

describe('parseFilter', () => {
  it('says while a quote is open, and only then', () => {
    expect(parseFilter('tag:"').isQuoteOpen).toBe(true)
    expect(parseFilter('tag:"To ').isQuoteOpen).toBe(true)
    expect(parseFilter('tag:"To do').isQuoteOpen).toBe(true)
    expect(parseFilter('tag:"say ""').isQuoteOpen).toBe(true)
    expect(parseFilter('tag:"To do"').isQuoteOpen).toBe(false)
    expect(parseFilter('"To do').isQuoteOpen).toBe(false)
  })

  it('places each tag in the pattern, quotes included', () => {
    const pattern = 'x tag:red,"To do" y'
    const spans = parseFilter(pattern).tags.map((tag) => pattern.slice(tag.start, tag.end))
    expect(spans).toEqual(['red', '"To do"'])
  })

  it('keeps what follows a closing quote in the tag, so it names no tag by accident', () => {
    expect(parseFilter('tag:"red"x').tags[0].text).toBe('redx')
  })
})

describe('withTags', () => {
  it('writes colors in lowercase, other names as spelled, quoted where they need it', () => {
    expect(writeTags([red, toDo, { name: 'Reference', isColor: false }])).toBe('tag:red,"To do",Reference')
  })

  it('keeps the name, and leaves a space so typing goes on with one', () => {
    expect(withTags('', [red])).toBe('tag:red ')
    expect(withTags('report', [red, blue])).toBe('tag:red,blue report')
    expect(withTags('tag:red report', [blue])).toBe('tag:blue report')
    expect(withTags('report tag:red', [])).toBe('report')
    expect(withTags('tag:red ', [])).toBe('')
  })

  it.each(['To do', 'a,b', 'say "hi"', '"', 'Ärger', 'x y,"z"'])('reads back %s as it was', (name) => {
    const written = withTags('report', [{ name, isColor: false }, red])
    expect(namedTags(parseFilter(written))).toEqual([name, 'red'])
    expect(parseFilter(written).name).toBe('report')
  })
})

describe('splitTagsAndName', () => {
  it('parts the tags, which go on filtering, from the name, which jumps', () => {
    expect(splitTagsAndName('tag:red,"To do" report x')).toEqual({ tags: 'tag:red,"To do" ', name: 'report x' })
    expect(splitTagsAndName('report')).toEqual({ tags: '', name: 'report' })
    expect(splitTagsAndName('tag:red')).toEqual({ tags: 'tag:red ', name: '' })
  })
})
