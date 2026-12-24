import { afterEach, describe, expect, it, vi } from 'vitest'
import {
  currentRedTagName,
  isSystemColorTag,
  loadSystemTagColorNames,
  setSystemTagColorNamesForTest,
} from './system-color-tags.svelte'

const getSystemTagColorNames = vi.hoisted(() => vi.fn())
vi.mock('#lib/tauri-commands/index.js', () => ({ getSystemTagColorNames }))

const seven = (red: string[]): string[][] => [[], [], ['Bíbor'], [], [], red, []]

describe('isSystemColorTag across languages', () => {
  afterEach(() => {
    setSystemTagColorNamesForTest([])
  })

  it("knows a color by every name macOS gives it, whatever Cmdr's language", () => {
    expect(isSystemColorTag({ name: 'Piros', color: 6 })).toBe(false)
    setSystemTagColorNamesForTest(seven(['Red', 'Piros', 'Röd']))
    expect(isSystemColorTag({ name: 'Piros', color: 6 })).toBe(true)
    expect(isSystemColorTag({ name: 'röd', color: 6 })).toBe(true)
    expect(isSystemColorTag({ name: 'Bíbor', color: 3 }), 'either Unicode form').toBe(true)
  })

  it('still needs the name to be THAT color', () => {
    setSystemTagColorNamesForTest(seven(['Piros']))
    expect(isSystemColorTag({ name: 'Piros', color: 4 })).toBe(false)
    expect(isSystemColorTag({ name: 'Piros', color: 0 })).toBe(false)
  })
})

describe('loadSystemTagColorNames', () => {
  it("brings every language's names and red's name on this Mac, in one read", async () => {
    getSystemTagColorNames.mockResolvedValue({ byColor: seven(['Red', 'Rot']), currentRed: 'Rot' })
    expect(currentRedTagName()).toBeNull()
    await loadSystemTagColorNames()
    await loadSystemTagColorNames()
    expect(getSystemTagColorNames).toHaveBeenCalledTimes(1)
    expect(currentRedTagName()).toBe('Rot')
    expect(isSystemColorTag({ name: 'Rot', color: 6 })).toBe(true)
    setSystemTagColorNamesForTest([])
  })
})
