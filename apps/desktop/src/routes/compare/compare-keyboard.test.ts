/** The compare keys come from the shortcuts registry, so a rebinding moves them and an emptied list turns them off. */
import { afterEach, describe, expect, it, vi } from 'vitest'

const overrides = vi.hoisted(() => new Map<string, string[]>())

vi.mock('#lib/shortcuts/shortcuts-store.js', async (importOriginal) => {
  const actual = await importOriginal<typeof import('#lib/shortcuts/shortcuts-store.js')>()
  return {
    ...actual,
    getEffectiveShortcuts: (id: string) => overrides.get(id) ?? actual.getDefaultShortcuts(id),
  }
})

import { compareKeyAction } from './compare-keyboard'

const key = (k: string, mods: KeyboardEventInit = {}) =>
  new KeyboardEvent('keydown', { key: k, cancelable: true, ...mods })

afterEach(() => {
  overrides.clear()
})

describe('compareKeyAction', () => {
  it('routes the default Alt+arrows to the next and previous change', () => {
    expect(compareKeyAction(key('ArrowDown', { altKey: true }))).toBe('nextChange')
    expect(compareKeyAction(key('ArrowUp', { altKey: true }))).toBe('prevChange')
  })

  it('leaves plain arrows to the scroller', () => {
    expect(compareKeyAction(key('ArrowDown'))).toBeNull()
    expect(compareKeyAction(key('ArrowUp'))).toBeNull()
  })

  it('follows a rebinding and drops the old key', () => {
    overrides.set('compare.nextChange', ['Ctrl+N'])

    expect(compareKeyAction(key('n', { ctrlKey: true, code: 'KeyN' }))).toBe('nextChange')
    expect(compareKeyAction(key('ArrowDown', { altKey: true }))).toBeNull()
  })

  it('an emptied list turns the key off', () => {
    overrides.set('compare.prevChange', [])

    expect(compareKeyAction(key('ArrowUp', { altKey: true }))).toBeNull()
  })
})
