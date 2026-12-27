/**
 * A volume's color in the volume switcher (#1616), driven the way a person does: into the row's
 * submenu, over the grid with the arrows or the pointer, and out through the setting to the tint
 * a pane on that volume wears.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushSync, tick } from 'svelte'

const store = vi.hoisted(() => ({
  values: new Map<string, unknown>(),
  subscribers: new Map<string, (value: unknown) => void>(),
}))

vi.mock('#lib/settings/settings-store.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('#lib/settings/settings-store.js')>()),
  getSetting: (id: string) => store.values.get(id) ?? (id === 'appearance.volumeColors' ? '{}' : 'none'),
  setSetting: (id: string, value: unknown) => {
    store.values.set(id, value)
    store.subscribers.get(id)?.(value)
  },
  onSpecificSettingChange: (id: string, listener: (value: unknown) => void) => {
    store.subscribers.set(id, listener)
    return () => store.subscribers.delete(id)
  },
}))

import { openWithRows, press, stubs, switcherSurface, volumeRows } from './test-volume-breadcrumb-harness'
import { cleanupVolumeTints, getPaneTintName, initVolumeTints } from '../pane/volume/volume-tint.svelte'

const stick = {
  id: 'local-stick',
  name: 'Stick',
  path: '/Volumes/Stick',
  category: 'attached_volume',
  isEjectable: false,
}
const cloud = {
  id: 'cloud-icloud',
  name: 'iCloud Drive',
  path: '/Users/test/Library/Mobile Documents/com~apple~CloudDocs',
  category: 'cloud_drive',
  isEjectable: false,
}

async function settle(): Promise<void> {
  await tick()
  flushSync()
  await tick()
}

/** Right-clicks a volume's row. */
async function openSubmenuOf(volumeId: string): Promise<void> {
  volumeRows()
    .find((row) => row.getAttribute('data-menu-row') === volumeId)
    ?.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }))
  await settle()
  expect(submenu()).not.toBeNull()
}

function submenu(): Element | null {
  return document.querySelector('[data-menu-submenu]')
}

function colorRow(name: string): HTMLElement | null {
  return submenu()?.querySelector<HTMLElement>(`[data-menu-row$=":color:${name}"]`) ?? null
}

beforeEach(() => {
  store.values.clear()
  store.subscribers.clear()
  stubs.volumes = null
  initVolumeTints()
})
afterEach(cleanupVolumeTints)

describe('a volume’s color in the volume switcher', () => {
  it('names the grid, each color, and which one is set, for a screen reader', async () => {
    await openWithRows([stick])
    await openSubmenuOf(stick.id)
    const colors = submenu()?.querySelector('[role="group"][aria-label="Pane color"]')
    const options = [...(colors?.querySelectorAll('[role="menuitemradio"]') ?? [])]
    expect(options).toHaveLength(13)
    expect(options[0].getAttribute('aria-label')).toBe('Red')
    expect(options.filter((option) => option.getAttribute('aria-checked') === 'true')).toEqual([colorRow('none')])
    expect(colorRow('none')?.textContent.trim()).toBe('No color')
  })

  it('takes a color by keyboard alone, and “No color” gives it back', async () => {
    store.values.set('appearance.tintLocal', 'green')
    cleanupVolumeTints()
    initVolumeTints()
    await openWithRows([stick])
    // Favorites, then the stick; its submenu starts on “Set shortcut key…”.
    press('ArrowDown')
    press('ArrowRight')
    press('ArrowDown')
    press('ArrowRight')
    press('ArrowDown')
    await settle()
    const picked = submenu()?.querySelector('[data-highlighted]')?.getAttribute('aria-label')
    expect(picked).toBe('Blue')
    press('Enter')
    await settle()
    expect(switcherSurface()).toBeNull()
    expect(getPaneTintName('local-stick', 'exfat', 'attached_volume')).toBe('blue')

    await openWithRows([stick])
    await openSubmenuOf(stick.id)
    expect(colorRow('blue')?.getAttribute('aria-checked')).toBe('true')
    colorRow('none')?.click()
    await settle()
    expect(getPaneTintName('local-stick', 'exfat', 'attached_volume')).toBe('green')
  })

  it('offers it on a cloud drive too, and colors only that volume', async () => {
    await openWithRows([stick, cloud])
    await openSubmenuOf(cloud.id)
    colorRow('blue')?.click()
    await settle()
    expect(getPaneTintName(cloud.id, undefined, 'cloud_drive')).toBe('blue')
    expect(getPaneTintName('root', 'apfs', 'main_volume')).toBeNull()
  })

  it('offers none on the Servers row, which is a door to every server', async () => {
    await openWithRows([stick])
    volumeRows()
      .find((row) => row.getAttribute('data-menu-row') === 'network')
      ?.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }))
    await settle()
    expect(volumeRows().some((row) => row.getAttribute('data-menu-row') === 'network')).toBe(true)
    expect(colorRow('red')).toBeNull()
  })
})
