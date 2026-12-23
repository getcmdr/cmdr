/**
 * Every window follows the "Size colors" and "Date colors" settings.
 *
 * Each window is its own webview with its own `<html>`, so each has to set the palette attributes
 * itself, from its own copy of the settings. A window that forgets shows `app.css`'s base palette
 * whatever the setting says, and nothing throws. So this runs each window's real init over a stored
 * choice, then sends it the change event another window would.
 */
import { readFileSync } from 'node:fs'
import path from 'node:path'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { RestrictedWindowSettings } from '#lib/ipc/bindings.js'
import { getDefaultValue } from './settings-registry'
// Static on purpose, to warm Vite's transform cache outside any test's timeout: each test
// re-imports this module fresh, and a cold transform takes seconds.
import { WINDOW_SETTINGS_ACCESS } from './window-settings'

type SettingChanged = (event: { payload: { id: string; value: unknown; explicit: boolean } }) => void

/** What `settings.json` holds, and the window's cross-window listener. */
const world = vi.hoisted(() => ({
  disk: new Map<string, unknown>(),
  settingChanged: undefined as SettingChanged | undefined,
}))

vi.mock('@tauri-apps/plugin-store', () => ({
  load: () =>
    Promise.resolve({
      get: (key: string) => Promise.resolve(world.disk.get(key)),
      set: (key: string, value: unknown) => {
        world.disk.set(key, value)
        return Promise.resolve()
      },
      delete: (key: string) => Promise.resolve(world.disk.delete(key)),
      has: (key: string) => Promise.resolve(world.disk.has(key)),
      keys: () => Promise.resolve([...world.disk.keys()]),
      save: () => Promise.resolve(),
    }),
}))

vi.mock('@tauri-apps/api/event', () => ({
  listen: (event: string, listener: SettingChanged) => {
    if (event === 'settings:changed') world.settingChanged = listener
    return Promise.resolve(() => {})
  },
  emit: () => Promise.resolve(),
}))

vi.mock('./store-path', () => ({ resolveStorePath: (name: string) => Promise.resolve(name) }))

vi.mock('#lib/tauri-commands/settings.js', () => ({
  recordSettingsDefaults: () => Promise.resolve(),
  // Only what the allowlist carries, as `parse_restricted_window_settings` answers it.
  getRestrictedWindowSettings: (): Promise<Partial<RestrictedWindowSettings>> =>
    Promise.resolve({
      appearanceSizeColors: (world.disk.get('appearance.sizeColors') as string | undefined) ?? null,
    }),
}))

// Stateless and heavy, so passed through to load once per file: `docs/testing.md` § "Reloading a
// module per test".
vi.mock('./settings-registry', async (importOriginal) => await importOriginal())
vi.mock('./settings-migrations', async (importOriginal) => await importOriginal())
vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => await importOriginal())

/** Opens a window: a fresh module graph, then the init the root layout runs for its route. */
async function openWindow(route: string): Promise<void> {
  const { initWindowSettings } = await import('./window-settings')
  await initWindowSettings(route)
}

/** Another window changed (or, with `explicit` off, reset) a setting. */
function changeElsewhere(id: string, value: unknown, explicit = true): void {
  if (!world.settingChanged) throw new Error('The window never subscribed to setting changes')
  world.settingChanged({ payload: { id, value, explicit } })
}

const root = document.documentElement

beforeEach(() => {
  vi.resetModules()
  world.disk.clear()
  world.settingChanged = undefined
  delete root.dataset.sizeColors
  delete root.dataset.dateColors
})

const windows = Object.entries(WINDOW_SETTINGS_ACCESS)

describe.each(windows)('the window at %s', (route) => {
  it('shows sizes plain when the setting was never touched', async () => {
    await openWindow(route)
    expect(root.dataset.sizeColors).toBe('none')
    expect(root.dataset.dateColors).toBe('none')
  })

  it('takes the stored size colors at start', async () => {
    world.disk.set('appearance.sizeColors', 'app')
    await openWindow(route)
    expect(root.dataset.sizeColors).toBe('app')
  })

  it('follows a size colors change while open, back to None included', async () => {
    await openWindow(route)
    changeElsewhere('appearance.sizeColors', 'rainbow')
    expect(root.dataset.sizeColors).toBe('rainbow')
    changeElsewhere('appearance.sizeColors', 'none')
    expect(root.dataset.sizeColors).toBe('none')
  })

  it('goes plain when another window resets the setting', async () => {
    world.disk.set('appearance.sizeColors', 'rainbow')
    await openWindow(route)
    changeElsewhere('appearance.sizeColors', undefined, false)
    expect(root.dataset.sizeColors).toBe('none')
  })
})

// A restricted window shows no dates, so its snapshot doesn't carry their palette:
// `routes/window-route-coverage.test.ts` fails when one starts to.
describe.each(windows.filter(([, access]) => access === 'full'))('dates in the window at %s', (route) => {
  it('take the stored colors at start, and follow a change', async () => {
    world.disk.set('appearance.dateColors', 'wilting')
    await openWindow(route)
    expect(root.dataset.dateColors).toBe('wilting')
    changeElsewhere('appearance.dateColors', 'app')
    expect(root.dataset.dateColors).toBe('app')
    changeElsewhere('appearance.dateColors', 'none')
    expect(root.dataset.dateColors).toBe('none')
  })
})

describe('before the settings are read', () => {
  it('the page starts on the default palettes, so nothing flashes in color', () => {
    const page = new DOMParser().parseFromString(
      readFileSync(path.resolve(import.meta.dirname, '../../app.html'), 'utf8'),
      'text/html',
    )
    expect(page.documentElement.dataset.sizeColors).toBe(getDefaultValue('appearance.sizeColors'))
    expect(page.documentElement.dataset.dateColors).toBe(getDefaultValue('appearance.dateColors'))
  })
})
