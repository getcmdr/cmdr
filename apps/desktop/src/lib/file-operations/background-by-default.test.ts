/** "Run file operations in the background" (#1631): which press shows no progress dialog. */
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { pressOfQueuedKey, startsInBackground } from './background-by-default'

const settings = vi.hoisted(() => ({ runInBackground: false }))
vi.mock('#lib/settings/index.js', () => ({
  getSetting: (id: string) => (id === 'fileOperations.runInBackground' ? settings.runInBackground : undefined),
}))

beforeEach(() => {
  settings.runInBackground = false
})

describe('startsInBackground', () => {
  it('keeps Enter in the foreground and F2 in the background while the setting is off', () => {
    expect(startsInBackground('main')).toBe(false)
    expect(startsInBackground('other')).toBe(true)
  })

  it('swaps the two while it is on', () => {
    settings.runInBackground = true
    expect(startsInBackground('main')).toBe(true)
    expect(startsInBackground('other')).toBe(false)
  })
})

describe('pressOfQueuedKey', () => {
  it('reads an F2 typed ahead as the other press, and anything else as the main one', () => {
    expect(pressOfQueuedKey('F2')).toBe('other')
    expect(pressOfQueuedKey('Enter')).toBe('main')
    expect(pressOfQueuedKey(undefined)).toBe('main')
  })
})
