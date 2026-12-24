import { describe, it, expect } from 'vitest'
import { paneWantsTags, type TagsWantedInputs } from './tags-wanted'

const base: TagsWantedInputs = {
  colorTags: true,
  filtersByTag: false,
  viewMode: 'full',
  tagsColumnShown: false,
  showTagsSetting: false,
  sortBy: 'name',
}

describe('paneWantsTags', () => {
  it('wants nothing when no column, no dots, and no tags sort ask for tags', () => {
    expect(paneWantsTags(base)).toBe(false)
  })

  it('wants tags for Name dots, in either view', () => {
    expect(paneWantsTags({ ...base, showTagsSetting: true })).toBe(true)
    expect(paneWantsTags({ ...base, showTagsSetting: true, viewMode: 'brief' })).toBe(true)
  })

  it('wants tags for a shown Tags column in Full view only', () => {
    expect(paneWantsTags({ ...base, tagsColumnShown: true })).toBe(true)
    expect(paneWantsTags({ ...base, tagsColumnShown: true, viewMode: 'brief' })).toBe(false)
  })

  it('wants tags for a sort by tags, whatever else is on', () => {
    expect(paneWantsTags({ ...base, sortBy: 'tags' })).toBe(true)
    expect(paneWantsTags({ ...base, sortBy: 'tags', viewMode: 'brief' })).toBe(true)
  })

  it('wants nothing off macOS, whatever the setting or the sort', () => {
    expect(paneWantsTags({ ...base, colorTags: false, showTagsSetting: true, sortBy: 'tags' })).toBe(false)
  })

  it('wants them while the filter names a tag, with no tag shown anywhere', () => {
    expect(paneWantsTags({ ...base, filtersByTag: true })).toBe(true)
    expect(paneWantsTags({ ...base, colorTags: false, filtersByTag: true })).toBe(false)
  })
})
