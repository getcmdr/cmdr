import { afterEach, beforeEach, describe, expect, it } from 'vitest'

import { _setLocaleForTests } from '#lib/intl/locale.js'
import { undoSkipMessage } from './ask-cmdr-labels'

/** On a store that renames by copying (S3), an undo can bring the old name back and still have the
 *  new one: the file is there twice, which "left alone" would get wrong. */
describe('a renamed item that ended up under both names', () => {
  beforeEach(() => {
    _setLocaleForTests('en-US')
  })
  afterEach(() => {
    _setLocaleForTests(null)
  })

  it.each([
    'movedCopyInUse',
    'movedCopyStays',
    'bothKept',
    'homeChanged',
    'movedCopyChanged',
    'movedCopyHoldsMore',
  ] as const)('says so for %s, named or counted', (reason) => {
    expect(undoSkipMessage({ reason, count: 1, exampleName: 'a.txt' })).toBe(
      'a.txt is there under both names now. Delete the one you don’t need.',
    )
    expect(undoSkipMessage({ reason, count: 2, exampleName: 'a.txt' })).toBe(
      '2 items are there under both names now. Delete the ones you don’t need.',
    )
  })
})
