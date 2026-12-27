/**
 * Tests for `handleTagsSkipped`: the warning raised when a tag toggle leaves files
 * whose existing tags couldn't be read untouched.
 */

import { describe, it, expect, vi, beforeEach } from 'vitest'

const { addToastMock } = vi.hoisted(() => ({
  addToastMock: vi.fn(() => 'toast-id'),
}))

vi.mock('#lib/ui/toast/index.js', () => ({
  addToast: addToastMock,
}))

import { handleTagsSkipped, TAGS_SKIPPED_TOAST_ID } from './tags-skipped-toast'

beforeEach(() => {
  vi.clearAllMocks()
})

describe('handleTagsSkipped', () => {
  it('raises one deduped warning naming the count', () => {
    handleTagsSkipped({ count: 3, gone: 0 })

    expect(addToastMock).toHaveBeenCalledOnce()
    const [message, options] = addToastMock.mock.calls[0] as unknown as [string, unknown]
    expect(message).toContain('3 items')
    expect(options).toEqual({ id: TAGS_SKIPPED_TOAST_ID, level: 'warn', timeoutMs: 15_000 })
  })

  it('uses the singular form for one file', () => {
    handleTagsSkipped({ count: 1, gone: 0 })

    const [message] = addToastMock.mock.calls[0] as unknown as [string]
    expect(message).toContain('one item')
  })

  // "Check that you can open it" sends a person after a file that isn't there.
  it('says a deleted file is gone, and only that', () => {
    handleTagsSkipped({ count: 0, gone: 1 })

    const [message] = addToastMock.mock.calls[0] as unknown as [string]
    expect(message).toBe('One item isn’t there anymore, so its tags can’t change.')
  })

  it('says both of a selection with both', () => {
    handleTagsSkipped({ count: 1, gone: 2 })

    const [message] = addToastMock.mock.calls[0] as unknown as [string]
    expect(message).toContain('Check that you can open it')
    expect(message).toContain('2 items aren’t there anymore')
  })
})
