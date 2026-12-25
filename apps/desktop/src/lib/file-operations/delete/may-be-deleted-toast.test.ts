import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { _setLocaleForTests } from '#lib/intl/locale.js'

const { addToast } = vi.hoisted(() => ({ addToast: vi.fn() }))
vi.mock('#lib/ui/toast/index.js', () => ({ addToast }))

import { composeMayBeDeletedMessage, raiseMayBeDeletedToast } from './may-be-deleted-toast'

describe('an item Windows may have deleted for good', () => {
  beforeEach(() => {
    _setLocaleForTests('en-US')
    addToast.mockClear()
  })

  afterEach(() => {
    _setLocaleForTests(null)
  })

  it('names the item and where to look', () => {
    expect(composeMayBeDeletedMessage({ itemCount: 1, paths: ['/C:/work/notes.txt'] })).toBe(
      'Windows didn’t say where it put notes.txt, so it may be deleted for good. Look in the Recycle Bin.',
    )
  })

  it('names several, and counts the ones past the list', () => {
    expect(composeMayBeDeletedMessage({ itemCount: 5, paths: ['/C:/a.txt', '/C:/b.txt'] })).toBe(
      'Windows didn’t say where it put a.txt, b.txt, and 3 more, so they may be deleted for good. Look in the Recycle Bin.',
    )
  })

  it('stays on screen until closed, and says nothing for an ordinary ending', () => {
    raiseMayBeDeletedToast(null)
    expect(addToast).not.toHaveBeenCalled()

    raiseMayBeDeletedToast({ itemCount: 1, paths: ['/C:/a.txt'] })
    expect(addToast).toHaveBeenCalledExactlyOnceWith(expect.any(String), {
      level: 'warn',
      dismissal: 'persistent',
      id: 'may-be-deleted:1:/C:/a.txt',
    })
  })
})
