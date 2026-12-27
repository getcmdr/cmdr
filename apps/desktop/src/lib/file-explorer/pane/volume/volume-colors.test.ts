/**
 * Each volume's own color (#1616): what's stored, and what a pane shows for it. The settings
 * store is a stand-in that keeps its values across `cleanupVolumeTints` / `initVolumeTints`, which
 * is what a restart is to this module.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const subscribers = new Map<string, (value: unknown) => void>()
const settings = new Map<string, string>()

vi.mock('#lib/settings/settings-store.js', () => ({
  getSetting: (id: string) => settings.get(id) ?? (id === 'appearance.volumeColors' ? '{}' : 'none'),
  setSetting: vi.fn((id: string, value: string) => {
    settings.set(id, value)
    subscribers.get(id)?.(value)
  }),
  resetSetting: vi.fn(),
  isModified: vi.fn(() => false),
  onSpecificSettingChange: (id: string, cb: (value: unknown) => void) => {
    subscribers.set(id, cb)
    return () => subscribers.delete(id)
  },
  onSettingChange: vi.fn(() => () => {}),
}))
vi.mock('#lib/utils/webkit-compat.js', () => ({ hasColorMix: true, logWebkitCompat: vi.fn() }))

import { setSetting } from '#lib/settings/settings-store.js'
import { followVolumeColor, parseVolumeColors, setVolumeColor } from './volume-colors'
import {
  cleanupVolumeTints,
  getPaneTintBg,
  getPaneTintName,
  getVolumeColor,
  initVolumeTints,
} from './volume-tint.svelte'

const STICK = 'local-stick-aaaa'

beforeEach(() => {
  settings.clear()
  subscribers.clear()
  vi.mocked(setSetting).mockClear()
  initVolumeTints()
})
afterEach(cleanupVolumeTints)

describe('a volume’s own color', () => {
  it('tints its panes at once, and wins over the tint Settings gives its kind', () => {
    setSetting('appearance.tintLocal', 'blue')
    setVolumeColor(STICK, 'red')
    expect(getPaneTintName(STICK, 'exfat', 'attached_volume')).toBe('red')
    expect(getPaneTintBg(STICK, 'exfat', 'attached_volume')).toContain('var(--color-tint-red)')
    expect(getPaneTintName('root', 'apfs', 'main_volume')).toBe('blue')
  })

  it('goes back to the Settings tint on “No color”, and leaves no entry behind', () => {
    setSetting('appearance.tintLocal', 'blue')
    setVolumeColor(STICK, 'red')
    setVolumeColor(STICK, null)
    expect(getPaneTintName(STICK, 'exfat', 'attached_volume')).toBe('blue')
    expect(settings.get('appearance.volumeColors')).toBe('{}')
  })

  it('survives a restart', () => {
    setVolumeColor(STICK, 'teal')
    cleanupVolumeTints()
    initVolumeTints()
    expect(getVolumeColor(STICK)).toBe('teal')
  })

  it('belongs to the volume’s id, so a second drive with the same name has none', () => {
    setVolumeColor(STICK, 'teal')
    expect(getVolumeColor('local-stick-bbbb')).toBeNull()
  })

  it('writes nothing when the color is already the one picked', () => {
    setVolumeColor(STICK, null)
    expect(setSetting).not.toHaveBeenCalled()
  })
})

describe('followVolumeColor', () => {
  it('moves the color to the id a moved server’s place has now, once', () => {
    setVolumeColor('smb-old', 'pink')
    followVolumeColor('smb-old', 'smb-new')
    followVolumeColor('smb-old', 'smb-new')
    expect(getVolumeColor('smb-old')).toBeNull()
    expect(getVolumeColor('smb-new')).toBe('pink')
  })

  it('leaves the new id’s own color alone when the old one had none', () => {
    setVolumeColor('smb-new', 'pink')
    followVolumeColor('smb-old', 'smb-new')
    expect(getVolumeColor('smb-new')).toBe('pink')
  })
})

describe('parseVolumeColors', () => {
  it('reads anything unreadable as no colors, and drops colors we don’t have', () => {
    for (const raw of ['', 'not json', 'null', '[]', '"red"']) expect(parseVolumeColors(raw).size).toBe(0)
    expect([...parseVolumeColors('{"a":"red","b":"none","c":"mauve","d":3}')]).toEqual([['a', 'red']])
  })
})
