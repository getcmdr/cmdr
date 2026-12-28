/**
 * Mounting a real `VolumeBreadcrumb` in a unit test: the module stand-ins, the stubs a test swaps,
 * and helpers that read and press the open switcher the way a person does. Shared by
 * `VolumeBreadcrumb.chip.svelte.test.ts` and `VolumeBreadcrumb.switcher.svelte.test.ts`.
 */

import { vi, afterEach } from 'vitest'
import { mount, tick, flushSync } from 'svelte'
import VolumeBreadcrumb from './VolumeBreadcrumb.svelte'
import { realStatuses } from './test-drive-statuses.svelte'
import type { VolumeChangePayload } from '../pane/types'

export const ejectVolume = vi.fn(() => Promise.resolve())
export const disconnectPlace = vi.fn(() => Promise.resolve(true))
export const hasServerSecret = vi.fn(() => Promise.resolve(true))
export const listSavedServers = vi.fn(() =>
  Promise.resolve([{ id: 'sftp-nas-local-22-test_user_1', places: [{ volumeId: 'sftp-nas-local-22-test_user_1' }] }]),
)

/**
 * The volume list the store mock answers with. Swappable so the server-row block
 * can put a place in the switcher without shifting the favorite indices every
 * other block here counts on.
 */
const hoistedStubs = vi.hoisted(() => ({
  volumes: null as unknown[] | null,
  ejecting: new Set<string>(),
  /**
   * The per-drive index status the freshness badge renders from. `null` means the
   * fetch answers "nothing to show", so no row grows a badge — which is what every
   * block here except the drive-index one wants.
   */
  indexStatus: null as Record<string, unknown> | null,
  /** What `resolvePathVolume` answers: the volume the checkmark tracks. */
  containingVolumeId: 'root',
  /**
   * What Rust answers for a share's "Use Cmdr's fast direct connection" switch. `null`
   * means no switch, so no row: what every block here except the share submenu's wants.
   */
  directSwitch: null as boolean | null,
}))
export const stubs = hoistedStubs

export const connectDirectly = vi.fn(() => Promise.resolve({ kind: 'connected' }))
export const setSmbDirectConnectionEnabled = vi.fn(() => Promise.resolve('saved'))

// What checking a share's direct-connection switch runs. The component is the only importer here, so a factory
// mock costs nothing else.
vi.mock('../network/direct-connect', () => ({
  connectDirectly: (...args: unknown[]) => connectDirectly(...(args as [])),
}))

// The drive-index badge's own IPC module. `drive-index-manager.svelte.ts` imports this
// SUB-PATH, not the `#lib/tauri-commands` barrel mocked below, so it needs its own mock.
vi.mock('#lib/tauri-commands/indexing.js', () => ({
  getVolumeIndexStatusById: () =>
    Promise.resolve(stubs.indexStatus ? { status: 'ok', data: stubs.indexStatus } : { status: 'timedOut' }),
  onIndexFreshnessChanged: () => Promise.resolve(() => {}),
  onIndexScanStarted: () => Promise.resolve(() => {}),
  onIndexScanComplete: () => Promise.resolve(() => {}),
  onIndexScanAborted: () => Promise.resolve(() => {}),
}))

// The test DOM has no layout, so no scroll: a stub keeps `scrollHighlightedIntoView`
// from throwing into a floating promise, and lets a test watch it.
Element.prototype.scrollIntoView = vi.fn()

vi.mock('#lib/tauri-commands/index.js', () => ({
  resolvePathVolume: vi.fn(() => Promise.resolve({ volume: { id: stubs.containingVolumeId, path: '/' } })),
  upgradeToSmbVolume: vi.fn(() => Promise.resolve({ status: 'success' })),
  ejectVolume: (...args: unknown[]) => ejectVolume(...(args as [])),
  getVolumeSpace: vi.fn(() => Promise.resolve(null)),
  systemHasSavedSmbPassword: vi.fn(() => Promise.resolve(false)),
  upgradeToSmbVolumeUsingSavedPassword: vi.fn(() => Promise.resolve({ status: 'success' })),
  removeFavorite: vi.fn(() => Promise.resolve()),
  renameFavorite: vi.fn(() => Promise.resolve()),
  reorderFavorites: vi.fn(() => Promise.resolve()),
  stripFavoritePrefix: (id: string) => (id.startsWith('fav-') ? id.slice(4) : id),
  disconnectPlace: (...args: unknown[]) => disconnectPlace(...(args as [])),
  forgetServer: vi.fn(() => Promise.resolve(true)),
  forgetServerSecret: vi.fn(() => Promise.resolve(true)),
  hasServerSecret: (...args: unknown[]) => hasServerSecret(...(args as [])),
  listSavedServers: () => listSavedServers(),
  getSmbDirectConnectionEnabled: () => Promise.resolve(stubs.directSwitch),
  setSmbDirectConnectionEnabled: (...args: unknown[]) => setSmbDirectConnectionEnabled(...(args as [])),
  addFavorite: vi.fn(() => Promise.resolve()),
  trackEvent: vi.fn(() => Promise.resolve()),
}))

vi.mock('#lib/stores/volume-store.svelte.js', () => ({
  getVolumes: () =>
    stubs.volumes ?? [
      { id: 'fav-1', name: 'Documents', path: '/Users/test/Documents', category: 'favorite', isEjectable: false },
      { id: 'fav-2', name: 'Downloads', path: '/Users/test/Downloads', category: 'favorite', isEjectable: false },
      { id: 'fav-3', name: 'Projects', path: '/Users/test/Projects', category: 'favorite', isEjectable: false },
      { id: 'root', name: 'Macintosh HD', path: '/', category: 'main_volume', isEjectable: false },
    ],
  getRowShortcuts: () => ({}),
  getVolumesTimedOut: () => false,
  isVolumesRefreshing: () => false,
  isVolumeRetryFailed: () => false,
  requestVolumeRefresh: vi.fn(),
}))

vi.mock('#lib/stores/volume-busy-store.svelte.js', () => ({
  isVolumeBusy: () => false,
  isVolumeEjecting: (id: string) => stubs.ejecting.has(id),
}))

vi.mock('#lib/ui/toast/index.js', () => ({ addToast: vi.fn(() => 'toast-id'), dismissToast: vi.fn() }))

vi.mock('#lib/settings/reactive-settings.svelte.js', () => ({
  formatFileSize: (n: number) => `${String(n)} B`,
  getFileSizeFormat: () => 'binary',
  getFileSizeUnit: () => 'bytes',
  getNetworkEnabled: () => true,
  getUseAppIconsForDocuments: () => false,
  // `volume-capabilities` reads it to classify a `.git`-portal path, which the favorites
  // menu's add row asks about.
  getShowVirtualGitPortal: () => false,
  // The drive-index badge's master switch. On, so a row carrying a status renders
  // the badge with its actions rather than the "indexing is off" note.
  getDriveIndexingEnabled: () => true,
  getMediaIndexEnabled: () => true,
  getDirectSmbConnection: () => true,
  getSwitcherFavoritesExpanded: () => false,
}))

vi.mock('#lib/icon-cache.js', async () => {
  const { writable } = await import('svelte/store')
  return {
    getCachedIcon: vi.fn().mockReturnValue('data:image/png;base64,'),
    getCachedCustomFolderIcon: () => undefined,
    iconCacheVersion: writable(0),
    prefetchIcons: vi.fn().mockResolvedValue(undefined),
  }
})

export interface BreadcrumbInstance {
  openVolumeChooser: () => void
  toggleVolumeChooser: () => void
  toggleFavoritesMenu: () => void
  closeHeaderMenu: () => void
  isHeaderMenuOpen: () => boolean
}

// ============================================================================
// The switcher is the house `Menu`: it PORTALS to `document.body`, carries the documented
// `data-*` hooks (`#lib/ui/DETAILS.md` § Menu), and catches keys on its own document capture
// listener. So these look at the document rather than the mount target, select on hooks
// rather than on classes, and press keys for real.
// ============================================================================

/** The open switcher's surface, or null when none is open. */
export function menuSurface(): HTMLElement | null {
  return document.querySelector('[data-menu]')
}

/**
 * The switcher's own surface, by name. A drive-index badge in a row opens a menu of its own,
 * which is a `[data-menu]` too, so ❌ `menuSurface()` can't answer "is the switcher still up"
 * once one is open: it would happily return the badge's menu instead.
 */
export function switcherSurface(): HTMLElement | null {
  return document.querySelector('[data-menu][aria-label="Volume switcher"]')
}

/** The main list's rows. The submenu is its own surface, so its row never lands here. */
export function menuRows(): NodeListOf<HTMLElement> {
  return document.querySelectorAll('[data-menu] [data-menu-row]')
}

/**
 * The VOLUME rows alone. The switcher leads with its favorites section's row (folded here,
 * so no favorite rows), so a pin counting volume rows by index has to skip it — ❌ don't fold
 * this back into `menuRows`, which several pins use to count what the menu really renders.
 */
export function volumeRows(): HTMLElement[] {
  return [...menuRows()].filter((row) => row.getAttribute('data-menu-row') !== 'menu-disclosure:favorites')
}

export function isHighlighted(row: Element | null | undefined): boolean {
  return row?.hasAttribute('data-highlighted') ?? false
}

/**
 * Press a key the way the app does. Returns true when the menu claimed it, which is the
 * answer the switcher's own `handleKeyDown` gave before the primitive took the keyboard.
 */
export function press(key: string, modifiers: KeyboardEventInit = {}): boolean {
  return !document.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...modifiers }))
}

// A switcher left open outlives its target div: it's portaled, and its key listener lives on
// the document. Escape closes whichever ones are open before the next test mounts — twice,
// because the first one only backs out of an open submenu.
afterEach(() => {
  press('Escape')
  press('Escape')
  document.body.innerHTML = ''
})

interface BreadcrumbProps {
  volumeId?: string
  currentPath?: string
  containingVolumeId?: string | null
  onVolumeChange?: (change: VolumeChangePayload) => void
}

let liveStatuses: ReturnType<typeof realStatuses> | undefined
afterEach(() => {
  liveStatuses?.dispose()
  liveStatuses = undefined
})

/** The real statuses over this file's mocks: the location bar makes them, and it isn't mounted here. */
export function testStatuses(): ReturnType<typeof realStatuses> {
  liveStatuses ??= realStatuses()
  return liveStatuses
}

export function mountBreadcrumb(props: BreadcrumbProps = {}): { instance: BreadcrumbInstance; target: HTMLDivElement } {
  const target = document.createElement('div')
  document.body.appendChild(target)
  const instance = mount(VolumeBreadcrumb, {
    target,
    // The pane resolves the containing volume and hands it down (`pane-volume-state`).
    props: {
      paneId: 'left' as const,
      volumeId: 'root',
      currentPath: '/Users/test',
      containingVolumeId: stubs.containingVolumeId,
      statuses: testStatuses().statuses,
      ...props,
    },
  }) as unknown as BreadcrumbInstance
  // Settle the chip's `bind:this`: the menu hangs under that element, so `open()` called
  // before the binding lands would have nothing to anchor to.
  flushSync()
  return { instance, target }
}

/** Opens the switcher over `rows` and hands back the mounted pieces. */
export async function openWithRows(
  rows: unknown[],
  props: BreadcrumbProps = {},
): Promise<{ instance: BreadcrumbInstance; target: HTMLDivElement }> {
  stubs.volumes = rows
  const mounted = mountBreadcrumb(props)
  mounted.instance.openVolumeChooser()
  await tick()
  flushSync()
  return mounted
}
