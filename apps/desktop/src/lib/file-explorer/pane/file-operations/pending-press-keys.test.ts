import { afterEach, beforeEach, describe, it, expect, onTestFinished, vi } from 'vitest'
import { runMenuClaim } from '#lib/commands/menu-claims.js'
import { withPlatform } from '#lib/platform/test-platform.js'
import { getDefaultShortcuts } from '#lib/shortcuts/index.js'
import { _resetDedupForTests, shouldDropCrossSourceDuplicate } from '../../../../routes/(main)/dispatch-dedup'
import { createPendingPressKeys } from './pending-press-keys'

const renameKeys = vi.hoisted(() => ({ live: null as string[] | null }))
vi.mock('#lib/shortcuts/shortcuts-store.js', async (importOriginal) => {
  const actual = await importOriginal<typeof import('#lib/shortcuts/shortcuts-store.js')>()
  return {
    ...actual,
    getLiveShortcuts: (id: Parameters<typeof actual.getLiveShortcuts>[0]) =>
      renameKeys.live ?? actual.getLiveShortcuts(id),
  }
})

const settings = vi.hoisted(() => ({ runInBackground: false }))
vi.mock('#lib/file-operations/background-by-default.js', () => ({
  startsInBackground: (press: string) => (press === 'main') === settings.runInBackground,
}))

function key(name: string, init: KeyboardEventInit = {}) {
  return new KeyboardEvent('keydown', { key: name, cancelable: true, ...init })
}

describe('createPendingPressKeys', () => {
  it('takes nothing while no press waits', () => {
    const keys = createPendingPressKeys()
    expect(keys.hold(key('Enter'))).toBe(false)
    expect(keys.hold(key('Escape'))).toBe(false)
  })

  it('holds one Enter for the waiting press and hands it over once', () => {
    const keys = createPendingPressKeys()
    const finish = keys.begin({ opens: 'transfer' })
    expect(keys.hold(key('Enter'))).toBe(true)
    expect(keys.hold(key('Enter'))).toBe(true)
    expect(finish().key).toBe('Enter')
    expect(finish()).toEqual({ operations: [] })
    // The press is over: Enter is the pane's again.
    expect(keys.hold(key('Enter'))).toBe(false)
  })

  it.each([
    [true, 0],
    [false, 1],
  ])('with the background default %s, lets %i repeats of a held Enter out after the wait', (byDefault, expected) => {
    settings.runInBackground = byDefault
    onTestFinished(() => {
      settings.runInBackground = false
      window.dispatchEvent(new Event('blur'))
    })
    const openFile = vi.fn()
    document.body.addEventListener('keydown', openFile)
    onTestFinished(() => {
      document.body.removeEventListener('keydown', openFile)
    })
    const keys = createPendingPressKeys()
    const finish = keys.begin({ opens: 'transfer' })
    keys.hold(key('Enter'))
    finish()

    // Started with no dialog, and the key is still down.
    document.body.dispatchEvent(key('Enter', { repeat: true, bubbles: true }))
    expect(openFile).toHaveBeenCalledTimes(expected)
  })

  it('lets Escape win over an Enter, whichever came first', () => {
    const keys = createPendingPressKeys()
    let finish = keys.begin({ opens: 'transfer' })
    keys.hold(key('Enter'))
    keys.hold(key('Escape'))
    expect(finish().key).toBe('Escape')

    finish = keys.begin({ opens: 'transfer' })
    keys.hold(key('Escape'))
    keys.hold(key('Enter'))
    expect(finish().key).toBe('Escape')
  })

  it('leaves every other key, and a modified Enter or Escape, to the pane', () => {
    const keys = createPendingPressKeys()
    const finish = keys.begin({ opens: 'transfer' })
    expect(keys.hold(key('ArrowDown'))).toBe(false)
    expect(keys.hold(key('a'))).toBe(false)
    expect(keys.hold(key('Enter', { metaKey: true }))).toBe(false)
    expect(keys.hold(key('Escape', { shiftKey: true }))).toBe(false)
    expect(finish()).toEqual({ operations: [] })
  })

  it('gives a newer press the keys, and an older press finishing late takes none of them', () => {
    const keys = createPendingPressKeys()
    const first = keys.begin({ opens: 'transfer' })
    keys.hold(key('Enter'))
    const second = keys.begin({ opens: 'transfer' })
    expect(first()).toEqual({ operations: [] })
    // The older press ending doesn't stop the newer one holding keys.
    expect(keys.hold(key('Escape'))).toBe(true)
    expect(second().key).toBe('Escape')
  })

  it('holds the operations given while a press waits, in order, and none otherwise', () => {
    const keys = createPendingPressKeys()
    expect(keys.holdOperation('copy')).toBe(false)
    const finish = keys.begin({ opens: 'transfer' })
    expect(keys.holdOperation('copy')).toBe(true)
    expect(keys.holdOperation('move')).toBe(true)
    expect(finish()).toEqual({ operations: ['copy', 'move'] })
    expect(keys.holdOperation('move')).toBe(false)
  })

  it('takes an operation after an Enter without keeping it, so it changes nothing the Enter confirmed', () => {
    const keys = createPendingPressKeys()
    const finish = keys.begin({ opens: 'transfer' })
    keys.holdOperation('move')
    keys.hold(key('Enter'))
    expect(keys.holdOperation('copy')).toBe(true)
    expect(finish()).toEqual({ key: 'Enter', operations: ['move'] })
  })

  it('drops the operations under an Escape', () => {
    const keys = createPendingPressKeys()
    const finish = keys.begin({ opens: 'transfer' })
    keys.holdOperation('move')
    keys.hold(key('Escape'))
    keys.holdOperation('copy')
    expect(finish()).toEqual({ key: 'Escape', operations: [] })
  })
})

describe('a name typed while New folder or New file waits', () => {
  function typing(...presses: KeyboardEvent[]) {
    const keys = createPendingPressKeys()
    const finish = keys.begin({ opens: 'name' })
    return { keys, finish, taken: presses.map((press) => keys.hold(press)) }
  }

  it('holds every printable key, Space and Shift included, in order', () => {
    const { finish, taken } = typing(
      key('M', { shiftKey: true }),
      key('y'),
      key(' '),
      // Shift still down from the capital: ⇧Space types a space, though Quick Look has the key.
      key(' ', { shiftKey: true }),
      key('é'),
      key('-'),
      key('2'),
    )
    expect(taken).toEqual(Array(7).fill(true))
    expect(finish()).toEqual({ typedName: 'My  é-2', operations: [] })
  })

  it('holds what ⌥ types on a Mac (`@` on Swedish and Hungarian keyboards), and leaves Alt to the menus elsewhere', () => {
    const at = () => key('@', { altKey: true })
    onTestFinished(withPlatform('macos'))
    expect(typing(key('a'), at(), key('b')).finish().typedName).toBe('a@b')
    withPlatform('windows')
    expect(typing(key('a'), at(), key('b')).finish().typedName).toBe('ab')
  })

  it('edits the held text with Backspace, down to an empty name', () => {
    expect(typing(key('a'), key('b'), key('Backspace')).finish().typedName).toBe('a')
    expect(typing(key('a'), key('Backspace'), key('Backspace')).finish().typedName).toBe('')
  })

  it('clears the name on a Backspace alone, as it would over the selected pre-fill', () => {
    const { finish, taken } = typing(key('Backspace'))
    expect(taken).toEqual([true])
    expect(finish().typedName).toBe('')
  })

  it('leaves ⌘ and ⌃ combos and keys that type nothing to the pane', () => {
    const { finish, taken } = typing(
      key('a', { metaKey: true }),
      key('a', { ctrlKey: true }),
      key('Backspace', { metaKey: true }),
      key('ArrowDown'),
      key('F5'),
      key('Tab'),
    )
    expect(taken).toEqual(Array(6).fill(false))
    expect(finish()).toEqual({ operations: [] })
  })

  it.each([{}, { shiftKey: true }])('takes and drops what follows an Enter (%o)', (held) => {
    const { finish, taken } = typing(key('a'), key('Enter', held), key('b'), key('Backspace'))
    expect(taken).toEqual([true, true, true, true])
    expect(finish().typedName).toBe('a')
  })

  it('gives the keys after an Escape back to the pane', () => {
    const { finish, taken } = typing(key('a'), key('Escape'), key('b'))
    expect(taken).toEqual([true, true, false])
    expect(finish().key).toBe('Escape')
  })

  it('holds no letters for another command', () => {
    const keys = createPendingPressKeys()
    for (const opens of ['transfer', 'delete', undefined] as const) {
      keys.begin({ opens })
      expect(keys.hold(key('a'))).toBe(false)
      expect(keys.hold(key(' '))).toBe(false)
      expect(keys.hold(key('Backspace'))).toBe(false)
    }
  })
})

describe('F2 while a copy, move, compress, or trash waits', () => {
  /** File > Rename as the dispatch core runs it: the echo of a key it already saw first, then the claim. */
  const menuRename = (): 'dropped' | 'claimed' | 'runs' => {
    if (shouldDropCrossSourceDuplicate('file.rename', 'menu')) return 'dropped'
    return runMenuClaim('file.rename') ? 'claimed' : 'runs'
  }

  beforeEach(() => {
    _resetDedupForTests()
    renameKeys.live = null
  })
  afterEach(() => {
    window.dispatchEvent(new KeyboardEvent('keyup', { key: 'F2' }))
  })

  it.each(['transfer', 'delete'] as const)('is held for a %s', (opens) => {
    const keys = createPendingPressKeys()
    const finish = keys.begin({ opens })
    expect(keys.hold(key('F2'))).toBe(true)
    expect(finish().key).toBe('F2')
    expect(keys.hold(key('F2'))).toBe(false)
  })

  it.each(['name', undefined] as const)('is not, for a press that opens %s', (opens) => {
    const keys = createPendingPressKeys()
    const finish = keys.begin({ opens })
    expect(keys.hold(key('F2'))).toBe(false)
    expect(menuRename()).toBe('runs')
    expect(finish().key).toBeUndefined()
  })

  it('is plain F2 only', () => {
    const keys = createPendingPressKeys()
    keys.begin({ opens: 'delete' })
    expect(keys.hold(key('F2', { shiftKey: true }))).toBe(false)
    expect(keys.hold(key('F2', { metaKey: true }))).toBe(false)
  })

  it('lets the first of Enter and F2 win, and Escape beat both', () => {
    const keys = createPendingPressKeys()
    let finish = keys.begin({ opens: 'transfer' })
    keys.hold(key('F2'))
    expect(keys.hold(key('Enter'))).toBe(true)
    expect(finish().key).toBe('F2')

    finish = keys.begin({ opens: 'transfer' })
    keys.hold(key('Enter'))
    expect(keys.hold(key('F2'))).toBe(true)
    expect(finish().key).toBe('Enter')

    finish = keys.begin({ opens: 'transfer' })
    keys.hold(key('F2'))
    keys.hold(key('Escape'))
    // The press is over, so this F2 is a rename again.
    expect(keys.hold(key('F2'))).toBe(false)
    expect(finish().key).toBe('Escape')
  })

  it('keeps the operations pressed before it, and none after', () => {
    const keys = createPendingPressKeys()
    const finish = keys.begin({ opens: 'transfer' })
    keys.holdOperation('move')
    keys.hold(key('F2'))
    expect(keys.holdOperation('copy')).toBe(true)
    expect(finish()).toEqual({ key: 'F2', operations: ['move'] })
  })

  it("is held off the native menu's road, when that takes the key first", () => {
    const keys = createPendingPressKeys()
    const finish = keys.begin({ opens: 'transfer' })
    expect(menuRename()).toBe('claimed')
    expect(finish().key).toBe('F2')
    expect(runMenuClaim('file.rename')).toBe(false)
  })

  it("drops the menu's echo of a held F2, even once the wait is over", () => {
    const keys = createPendingPressKeys()
    const finish = keys.begin({ opens: 'transfer' })
    keys.hold(key('F2'))
    finish()
    expect(menuRename()).toBe('dropped')
  })

  it("doesn't count the keydown echo of the menu's F2 for the next press", () => {
    const keys = createPendingPressKeys()
    keys.begin({ opens: 'transfer' })()
    const first = keys.begin({ opens: 'transfer' })
    menuRename()
    expect(first().key).toBe('F2')
    const second = keys.begin({ opens: 'transfer' })
    expect(keys.hold(key('F2'))).toBe(true)
    expect(second().key).toBeUndefined()
  })

  it("leaves the menu's Rename alone when another key is bound to it, and F2 still counts", () => {
    expect(getDefaultShortcuts('file.rename')[0]).toBe('F2')
    renameKeys.live = ['F9']
    const keys = createPendingPressKeys()
    const finish = keys.begin({ opens: 'transfer' })
    expect(menuRename()).toBe('runs')
    _resetDedupForTests()
    expect(keys.hold(key('F2'))).toBe(true)
    expect(finish().key).toBe('F2')
  })

  it("eats a held F2's auto-repeat after the wait, so it opens no rename editor", () => {
    const keys = createPendingPressKeys()
    const finish = keys.begin({ opens: 'transfer' })
    keys.hold(key('F2'))
    finish()
    const pane = vi.fn()
    document.body.addEventListener('keydown', pane)
    document.body.dispatchEvent(key('F2', { repeat: true, bubbles: true }))
    document.body.removeEventListener('keydown', pane)
    expect(pane).not.toHaveBeenCalled()
  })
})
