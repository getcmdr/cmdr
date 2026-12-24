/** What the Filter badge says for each pattern: the quiet parts, the shortening, and which hint wins. */
import { describe, expect, it } from 'vitest'
import type { ListingTag } from '#lib/ipc/bindings.js'
import { filterBadge, filterHintText, type BadgeInput } from './filter-badge-model'

const tag = (name: string, color = 0): ListingTag => ({ name, color, count: 1 })
const TAGS = [tag('To do', 3), tag('Reference'), tag('Blue', 4), tag('Red', 6)]

function badge(pattern: string, over: Partial<BadgeInput> = {}) {
  return filterBadge({
    pattern,
    hasTags: true,
    known: TAGS,
    filteringTagKeys: [],
    usedFallback: false,
    hasCaret: false,
    isPopoverOpen: false,
    ...over,
  })
}
/** The badge's text, with the quiet parts in square brackets. */
function drawn(pattern: string, over: Partial<BadgeInput> = {}): string {
  return badge(pattern, over)
    .spans.map((span) => (span.isQuiet ? `[${span.text}]` : span.text))
    .join('')
}

describe('the text', () => {
  it.each([
    ['report', 'report'],
    ['tag:red report', 'tag:red report'],
    ['tag:re', 'tag:[re]'],
    ['tag:red,bl x', 'tag:red,[bl] x'],
    ['tag:"to do"', 'tag:"to do"'],
    ['tag:"to do', 'tag:["to do]'],
    ['tag:', 'tag:'],
  ])('%s', (pattern, expected) => {
    expect(drawn(pattern)).toBe(expected)
  })

  it('shortens more than three tags and keeps the name, unless the caret is in it', () => {
    const long = 'tag:red,"To do",reference,blue report'
    expect(drawn(long)).toBe('tag:red,"To do",… report')
    expect(drawn('tag:red,teal,reference,blue')).toBe('tag:red,[teal],…')
    expect(drawn(long, { hasCaret: true })).toBe(long)
    expect(drawn('tag:red,blue,reference x')).toBe('tag:red,blue,reference x')
  })

  it('shows where to type while the popover is open with no filter', () => {
    expect(drawn('', { isPopoverOpen: true })).toBe('[tag:]')
    expect(badge('', { isPopoverOpen: true }).hint).toBeNull()
  })

  it('keeps a tag that still filters loud after the last file lost it', () => {
    expect(drawn('tag:gone', { filteringTagKeys: ['gone'] })).toBe('tag:gone')
    expect(badge('tag:gone', { filteringTagKeys: ['gone'] }).hint).toBeNull()
  })

  it('takes `tag:` as plain text where tags cannot be stored', () => {
    expect(drawn('tag:re', { hasTags: false, known: null })).toBe('tag:re')
    expect(badge('tag:re', { hasTags: false, known: null }).hint).toEqual({ kind: 'quickFind' })
  })
})

describe('the hint', () => {
  it.each([
    ['report', {}, { kind: 'quickFind' }],
    ['tag', { usedFallback: true }, { kind: 'noNames' }],
    ['tag:red ta', { usedFallback: true }, { kind: 'noNames' }],
    ['tag:red report', {}, null],
    ['tag:', { known: null }, { kind: 'readingTags' }],
    ['tag:', { known: [] }, { kind: 'noTagsHere' }],
    ['tag:teal', { known: [] }, { kind: 'noTagsHere' }],
    ['tag:', {}, { kind: 'typeTag', example: 'red' }],
    ['tag:red,', {}, { kind: 'typeTag', example: 'red' }],
    ['tag:', { known: [tag('Reference')] }, { kind: 'typeTag', example: 'Reference' }],
    ['tag:re', {}, { kind: 'candidates', tags: [tag('Red', 6), tag('Reference')] }],
    ['tag:"To', {}, { kind: 'candidates', tags: [tag('To do', 3)] }],
    ['tag:do', {}, { kind: 'unknownTag', name: 'do' }],
    ['tag:Teal x', {}, { kind: 'unknownTag', name: 'Teal' }],
  ] as const)('%s with %o', (pattern, over, expected) => {
    expect(badge(pattern, over).hint).toEqual(expected)
  })

  it('names at most three tags the typed text can become', () => {
    const known = ['Ra', 'Rb', 'Rc', 'Rd'].map((name) => tag(name))
    const { hint } = badge('tag:r', { known })
    expect(hint).toEqual({ kind: 'candidates', tags: known.slice(0, 3) })
  })

  it('reads aloud as a sentence, and stays silent where the match count says it', () => {
    expect(filterHintText({ kind: 'noNames' })).toBe('No names match. Type tag: to filter by tag')
    expect(filterHintText({ kind: 'readingTags' })).toBe('Reading tags…')
    expect(filterHintText({ kind: 'noTagsHere' })).toBe('No tags in this folder')
    expect(filterHintText({ kind: 'typeTag', example: 'red' })).toBe('Type a tag, like red')
    expect(filterHintText({ kind: 'candidates', tags: TAGS.slice(0, 2) })).toBe('To do, Reference')
    expect(filterHintText({ kind: 'unknownTag', name: 'teal' })).toBe('No “teal” tag in this folder')
    expect(filterHintText({ kind: 'quickFind' })).toBeNull()
    expect(filterHintText(null)).toBeNull()
  })
})
