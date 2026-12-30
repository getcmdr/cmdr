import { describe, it, expect } from 'vitest'
import type { OperationItems, OperationSnapshot } from '#lib/ipc/bindings.js'
import { keptRow } from '../partly-done/test-left-behind'
import { folderNames, itemsPhrase, operationVerb, itemsTooltip, locationName, shownLocation } from './row-items'

function items(over: Partial<OperationItems> = {}): OperationItems {
  return {
    count: 3,
    kinds: null,
    names: ['a', 'b', 'c'],
    from: '~/Dropbox',
    to: 'cmdr-s3-test/target',
    zipEdit: null,
    ...over,
  }
}

describe('itemsPhrase', () => {
  it('names folders first, then files, when the starter said which is which', () => {
    expect(itemsPhrase(items({ kinds: { files: 1, folders: 2 } }))).toBe('2 folders and 1 file')
  })

  it('names one kind alone', () => {
    expect(itemsPhrase(items({ count: 4, kinds: { files: 0, folders: 4 } }))).toBe('4 folders')
  })

  it('falls back to a plain item count, grouped', () => {
    expect(itemsPhrase(items({ count: 2000 }))).toBe('2,000 items')
  })

  // Two waiting copies both read "Copying 1 file a → drop", so nobody could tell which one "Start now" starts.
  it('names a lone item, whatever its kind', () => {
    const lone = { count: 1, names: ['a.jpg'] }
    expect(itemsPhrase(items({ ...lone, kinds: { files: 1, folders: 0 } }))).toBe('a.jpg')
    expect(itemsPhrase(items(lone))).toBe('a.jpg')
  })

  it('shortens a long name in the middle, so its extension stays', () => {
    const name = `${'very '.repeat(20)}long name.jpg`
    const shown = itemsPhrase(items({ count: 1, names: [name] }))
    expect(shown.length).toBeLessThanOrEqual(40)
    expect(shown).toMatch(/^very .*….*\.jpg$/)
    expect(itemsTooltip(items({ count: 1, names: [name] }))).toBe(name)
  })
})

describe('operationVerb', () => {
  it('calls an extract one, which is a copy by its type', () => {
    expect(operationVerb({ operationType: 'copy', items: items({ extracts: true }) })).toBe('Extracting')
    expect(operationVerb({ operationType: 'copy', items: items() })).toBe('Copying')
  })

  it('says what an edit of a zip does, and "Editing archive" only when nobody knows', () => {
    const verb = (zipEdit: OperationItems['zipEdit']) =>
      operationVerb({ operationType: 'archive_edit', items: items({ zipEdit }) })
    expect(verb('delete')).toBe('Deleting')
    expect(verb('copy')).toBe('Copying')
    expect(verb('create_folder')).toBe('Creating folder')
    expect(verb(null)).toBe('Editing archive')
    expect(operationVerb({ operationType: 'copy', items: null })).toBe('Copying')
  })
})

describe('itemsTooltip', () => {
  it('lists the names, one per line', () => {
    expect(itemsTooltip(items())).toBe('a\nb\nc')
  })

  it('says how many more there are past the names it has', () => {
    expect(itemsTooltip(items({ count: 2000, names: ['a', 'b'] }))).toBe('a\nb\n… and 1,998 more')
  })
})

describe('locationName', () => {
  it('is the last folder of a display path', () => {
    expect(locationName('~/Dropbox')).toBe('Dropbox')
    expect(locationName('cmdr-s3-test/target/folder')).toBe('folder')
  })

  it('keeps a path with nothing past its root whole', () => {
    expect(locationName('~')).toBe('~')
    expect(locationName('/')).toBe('/')
    expect(locationName('cmdr-s3-test')).toBe('cmdr-s3-test')
  })
})

describe('folderNames', () => {
  const row = (from: string | null, to: string | null, over: Partial<OperationSnapshot> = {}) =>
    keptRow({ items: { ...items(), from, to }, ...over })

  it('calls a server’s or phone’s top folder by its name', () => {
    expect(folderNames(row('~/photos', 'testnas'))).toEqual({ source: 'photos', destination: 'testnas' })
    expect(folderNames(row('Test phone', 'testnas/backup'))).toEqual({ source: 'Test phone', destination: 'backup' })
  })

  it('has none where the row names no folders of a copy or move', () => {
    expect(folderNames(keptRow({ items: null }))).toBeUndefined()
    expect(folderNames(row('~/photos', null, { operationType: 'delete' }))).toBeUndefined()
  })
})

describe('shownLocation', () => {
  it('shows an escaped byte as U+FFFD, the way every other path shows it', () => {
    expect(shownLocation('~/caf\u{10FEE9}')).toBe('~/caf�')
    expect(shownLocation(locationName('Phone/DCIM/caf\u{10FEE9}'))).toBe('caf�')
  })

  it('keeps a location with no escape as it came', () => {
    expect(shownLocation('cmdr-s3-test/target/folder')).toBe('cmdr-s3-test/target/folder')
    expect(shownLocation('~')).toBe('~')
  })
})
