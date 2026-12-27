/**
 * The picker's letters minus the DOM: which letter a row shows (the optimistic edit applied), the
 * one-key capture, and which command a save goes through.
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { flushSync } from 'svelte'

const setFavoriteShortcut = vi.fn<(id: string, letter: string | null) => Promise<void>>(() => Promise.resolve())
const setVolumeShortcut = vi.fn<(id: string, letter: string | null) => Promise<void>>(() => Promise.resolve())
const addToast = vi.fn<(...args: unknown[]) => void>()

vi.mock('#lib/tauri-commands/index.js', () => ({
  setFavoriteShortcut: (id: string, letter: string | null) => setFavoriteShortcut(id, letter),
  setVolumeShortcut: (id: string, letter: string | null) => setVolumeShortcut(id, letter),
  stripFavoritePrefix: (id: string) => (id.startsWith('fav-') ? id.slice(4) : id),
}))
vi.mock('#lib/ui/toast/index.js', () => ({
  addToast: (...args: unknown[]) => {
    addToast(...args)
  },
}))

import { createRowLetters, saveLocationLetter, type RowLetters } from './row-letters.svelte'

let published: Record<string, string> = $state({})
let dispose: (() => void) | undefined

function harness(): RowLetters {
  let letters!: RowLetters
  dispose = $effect.root(() => {
    letters = createRowLetters({ getLetters: () => published, getInputRef: () => undefined, save: saveLocationLetter })
  })
  flushSync()
  return letters
}

function press(letters: RowLetters, rowId: string, key: string): KeyboardEvent {
  const event = new KeyboardEvent('keydown', { key, cancelable: true })
  letters.handleKeyDown(event, rowId)
  return event
}

beforeEach(() => {
  published = { 'fav-1': 'D', root: 'C', network: 'S' }
  setFavoriteShortcut.mockClear()
  setVolumeShortcut.mockClear()
  addToast.mockClear()
})

afterEach(() => {
  dispose?.()
  dispose = undefined
})

describe('which letter a row shows', () => {
  it('reads the published letter by row id, favorites and volumes alike', () => {
    const letters = harness()
    expect(letters.letterOf('fav-1')).toBe('D')
    expect(letters.letterOf('root')).toBe('C')
    expect(letters.letterOf('network')).toBe('S')
    expect(letters.letterOf('smb-testshare')).toBeUndefined()
  })

  it('hides the menu letter of the row being edited, so the capture box stands alone', () => {
    const letters = harness()
    letters.startEdit('root')
    expect(letters.editingRowId).toBe('root')
    expect(letters.menuShortcutOf('root')).toBeUndefined()
    expect(letters.letterOf('root')).toBe('C')
    expect(letters.menuShortcutOf('network')).toBe('S')
    expect(letters.isEditing()).toBe(true)
  })
})

describe('assigning a letter', () => {
  it('saves a volume row through setVolumeShortcut, uppercased', () => {
    const letters = harness()
    letters.startEdit('smb-testshare')
    const event = press(letters, 'smb-testshare', 'n')
    expect(setVolumeShortcut).toHaveBeenCalledWith('smb-testshare', 'N')
    expect(setFavoriteShortcut).not.toHaveBeenCalled()
    expect(event.defaultPrevented).toBe(true)
    expect(letters.isEditing()).toBe(false)
  })

  it('saves a favorite through setFavoriteShortcut, by its bare id', () => {
    const letters = harness()
    letters.startEdit('fav-1')
    press(letters, 'fav-1', 'q')
    expect(setFavoriteShortcut).toHaveBeenCalledWith('1', 'Q')
  })

  it('moves a taken letter at once: the new owner shows it and the old one, a favorite, loses it', () => {
    const letters = harness()
    letters.startEdit('root')
    press(letters, 'root', 'd')
    expect(letters.letterOf('root')).toBe('D')
    expect(letters.letterOf('fav-1')).toBeUndefined()
  })

  it('clears with Delete or Backspace', () => {
    const letters = harness()
    letters.startEdit('root')
    press(letters, 'root', 'Backspace')
    expect(setVolumeShortcut).toHaveBeenCalledWith('root', null)
    expect(letters.letterOf('root')).toBeUndefined()
  })

  it('cancels with Escape and ignores keys that are no letter', () => {
    const letters = harness()
    letters.startEdit('root')
    press(letters, 'root', '1')
    expect(letters.isEditing()).toBe(true)
    press(letters, 'root', 'Escape')
    expect(letters.isEditing()).toBe(false)
    expect(setVolumeShortcut).not.toHaveBeenCalled()
  })

  it('leaves a modified key to the app (⌘A is no letter assignment)', () => {
    const letters = harness()
    letters.startEdit('root')
    letters.handleKeyDown(new KeyboardEvent('keydown', { key: 'a', metaKey: true }), 'root')
    expect(setVolumeShortcut).not.toHaveBeenCalled()
    expect(letters.isEditing()).toBe(true)
  })

  it('drops the optimistic letter once the store publishes it', () => {
    const letters = harness()
    letters.startEdit('root')
    press(letters, 'root', 'x')
    published = { ...published, root: 'X' }
    flushSync()
    published = { ...published, root: 'C' }
    expect(letters.letterOf('root')).toBe('C')
  })

  it('reverts and says so when the save is refused', async () => {
    setVolumeShortcut.mockImplementationOnce(() => Promise.reject(new Error('refused')))
    const letters = harness()
    letters.startEdit('root')
    press(letters, 'root', 'x')
    await vi.waitFor(() => {
      expect(addToast).toHaveBeenCalled()
    })
    expect(letters.letterOf('root')).toBe('C')
  })
})
