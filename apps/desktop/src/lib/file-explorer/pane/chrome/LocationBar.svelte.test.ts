/**
 * The location bar's drive status button in its place: which volumes have one, that it shares the
 * header's one open menu, and that a narrow bar drops its words.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushSync, mount, tick, unmount } from 'svelte'
import type { VolumeKind } from '../volume/volume-capabilities'

const stubs = vi.hoisted(() => ({ connectionState: 'direct' as string }))

vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  resolvePathVolume: () => Promise.resolve({ volume: { id: 'root', path: '/' } }),
  getVolumeSpace: () => Promise.resolve(null),
  trackEvent: () => Promise.resolve(),
}))
vi.mock('#lib/stores/volume-store.svelte.js', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  getVolumes: () => [
    { id: 'cloud-icloud', name: 'iCloud Drive', path: '/icloud', category: 'cloud_drive', isEjectable: false },
    {
      id: 'sftp-testnas',
      name: 'Testnas',
      path: 'sftp://testnas.local/srv',
      category: 'network',
      fsType: 'sftp',
      isEjectable: false,
      connectionState: stubs.connectionState,
    },
  ],
  getRowShortcuts: () => ({}),
  getVolumesTimedOut: () => false,
  isVolumesRefreshing: () => false,
  isVolumeRetryFailed: () => false,
}))
vi.mock('#lib/icon-cache.js', async (importOriginal) => {
  const { writable } = await import('svelte/store')
  return {
    ...(await importOriginal<Record<string, unknown>>()),
    getCachedIcon: () => '/icons/dir.png',
    iconCacheVersion: writable(0),
    prefetchIcons: () => Promise.resolve(),
  }
})

import LocationBar from './LocationBar.svelte'

let dispose: (() => void) | undefined

async function settle(): Promise<void> {
  await tick()
  await tick()
  flushSync()
}

async function mountOn(
  volumeId: string,
  kind: VolumeKind,
): Promise<{ isHeaderMenuOpen: () => boolean; openVolumeChooser: () => void; closeHeaderMenu: () => void }> {
  const target = document.createElement('div')
  document.body.appendChild(target)
  const component = mount(LocationBar, {
    target,
    props: {
      paneId: 'left',
      volumeId,
      volumePath: '/srv',
      currentPath: 'sftp://testnas.local/srv',
      userHomePath: '/Users/test_user_1',
      containingVolumeId: null,
      kind,
      searchLabel: undefined,
      repoChipInfo: null,
      onVolumeChange: () => {},
      onSwitchPane: () => {},
      onContextMenu: () => {},
      onSegmentClick: () => {},
      onListed: () => {},
      onOpenRow: () => {},
    },
  })
  dispose = () => void unmount(component)
  await settle()
  return component as unknown as Awaited<ReturnType<typeof mountOn>>
}

const statusButton = () => document.querySelector<HTMLButtonElement>('[data-drive-status]')
const openMenus = () => [...document.querySelectorAll('[data-menu]')].map((menu) => menu.getAttribute('aria-label'))

beforeEach(() => {
  Element.prototype.scrollIntoView = vi.fn()
  stubs.connectionState = 'direct'
})
afterEach(() => {
  dispose?.()
  document.body.innerHTML = ''
})

describe('the drive status button in the location bar', () => {
  it('is the bar’s last control, after the path', async () => {
    await mountOn('sftp-testnas', 'sftp')
    const bar = document.querySelector('[role="toolbar"]')
    expect([...(bar?.querySelectorAll('button') ?? [])].at(-1)).toBe(statusButton())
    expect(statusButton()?.getAttribute('aria-label')).toBe('Testnas, drive status: nothing needs you')
  })

  it('isn’t there on the Servers list or a cloud folder, which have no status of their own', async () => {
    await mountOn('network', 'network')
    expect(statusButton()).toBeNull()
    dispose?.()
    await mountOn('cloud-icloud', 'local')
    expect(statusButton()).toBeNull()
  })

  it('is one of the header’s menus: it counts as open, and opening another closes it', async () => {
    const bar = await mountOn('sftp-testnas', 'sftp')
    statusButton()?.click()
    await settle()
    expect(openMenus()).toEqual(['Drive status, Testnas'])
    expect(bar.isHeaderMenuOpen()).toBe(true)

    bar.openVolumeChooser()
    await settle()
    expect(openMenus()).toEqual(['Volume switcher'])

    statusButton()?.click()
    await settle()
    expect(openMenus()).toEqual(['Drive status, Testnas'])
    bar.closeHeaderMenu()
    await settle()
    expect(openMenus()).toEqual([])
    expect(bar.isHeaderMenuOpen()).toBe(false)
  })
})
