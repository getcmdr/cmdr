import { beforeEach, describe, expect, it, onTestFinished } from 'vitest'
import { withCapabilities } from '#lib/platform/test-platform.js'
import { setSystemTagColorNamesForTest } from '#lib/file-explorer/selection/system-color-tags.svelte.js'
import { readSearchText, tagExamples } from './search-tags'

beforeEach(() => withCapabilities('colorTags'))

describe('readSearchText', () => {
  it('reads colors, quoted names, and several tags beside other words', () => {
    expect(readSearchText('tag:red,"To do" report *.pdf', 'filename')).toEqual({
      tags: ['red', 'To do'],
      name: 'report *.pdf',
      hasTagWord: true,
    })
  })

  it('leaves a search without a tag word as it was typed', () => {
    expect(readSearchText('two  spaces', 'filename')).toEqual({ tags: [], name: 'two  spaces', hasTagWord: false })
  })

  it('keeps a tag word nobody finished as text, so it never asks for every file', () => {
    for (const text of ['tag:', 'tag:"To d']) {
      expect(readSearchText(text, 'filename')).toEqual({ tags: [], name: text, hasTagWord: true })
    }
  })

  it('keeps a quoted phrase whole, a `tag:` inside it included', () => {
    expect(readSearchText('tag:red "two  spaces" x', 'filename').name).toBe('"two  spaces" x')
    expect(readSearchText('app/"two  spaces" tag:red', 'filename').name).toBe('app/"two  spaces"')
    expect(readSearchText('"a tag:red"', 'filename')).toEqual({ tags: [], name: '"a tag:red"', hasTagWord: false })
    // A regular expression has no phrases, and neither has what the AI wrote.
    expect(readSearchText('"a tag:red', 'regex')).toEqual({ tags: ['red'], name: '"a', hasTagWord: true })
  })

  it('takes a tag word as plain text where files have no tags', () => {
    onTestFinished(withCapabilities())
    expect(readSearchText('tag:red', 'filename')).toEqual({ tags: [], name: 'tag:red', hasTagWord: false })
  })
})

describe('tagExamples', () => {
  const macCallsRed = (name: string | null) => {
    setSystemTagColorNamesForTest([], name)
    onTestFinished(() => {
      setSystemTagColorNamesForTest([])
    })
  }

  it("offers the red tag under the system's own name for it", () => {
    macCallsRed('Rot')
    expect(tagExamples()).toEqual([{ label: 'tag:rot', mode: 'filename', query: 'tag:rot' }])
  })

  it('quotes a name with a space, so the example reads back as one tag', () => {
    macCallsRed('Màu đỏ')
    const [example] = tagExamples()
    expect(example.query).toBe('tag:"màu đỏ"')
    expect(readSearchText(example.query, 'filename')).toEqual({ tags: ['màu đỏ'], name: '', hasTagWord: true })
  })

  it("offers nothing while the system's name isn't known", () => {
    macCallsRed(null)
    expect(tagExamples()).toEqual([])
  })

  it('offers nothing where files have no tags', () => {
    onTestFinished(withCapabilities())
    macCallsRed('Red')
    expect(tagExamples()).toEqual([])
  })
})
