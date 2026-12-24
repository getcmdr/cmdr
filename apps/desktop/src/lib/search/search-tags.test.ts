import { beforeEach, describe, expect, it, onTestFinished } from 'vitest'
import { withCapabilities } from '#lib/platform/test-platform.js'
import { readSearchText } from './search-tags'

beforeEach(() => withCapabilities('colorTags'))

describe('readSearchText', () => {
  it('reads colors, quoted names, and several tags beside other words', () => {
    expect(readSearchText('tag:red,"To do" report *.pdf')).toEqual({
      tags: ['red', 'To do'],
      name: 'report *.pdf',
      hasTagWord: true,
    })
  })

  it('leaves a search without a tag word as it was typed', () => {
    expect(readSearchText('two  spaces')).toEqual({ tags: [], name: 'two  spaces', hasTagWord: false })
  })

  it('keeps a tag word nobody finished as text, so it never asks for every file', () => {
    for (const text of ['tag:', 'tag:"To d']) {
      expect(readSearchText(text)).toEqual({ tags: [], name: text, hasTagWord: true })
    }
  })

  it('takes a tag word as plain text where files have no tags', () => {
    onTestFinished(withCapabilities())
    expect(readSearchText('tag:red')).toEqual({ tags: [], name: 'tag:red', hasTagWord: false })
  })
})
