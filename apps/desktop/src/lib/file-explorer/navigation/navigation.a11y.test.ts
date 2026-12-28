/**
 * Tier 3 a11y tests for the navigation strip: the volume breadcrumb, its row pieces, and
 * the two menus that hang off it.
 *
 * One file per component would cost about three times as much: `svelte-tests`
 * charges per test FILE, not per test (`docs/testing.md` § "What a test actually
 * costs"). Each block below keeps its component's own doc comment, fixtures, props,
 * and assertions.
 *
 * No stub here disagrees between blocks: the two `reactive-settings` sets overlap
 * only on `getFileSizeFormat`, and agree on it. Every `#lib/*` stub spreads the real
 * module first, so a block that never stubbed one still sees its un-stubbed exports.
 */

import { describe, it, expect, vi, afterEach } from 'vitest'
import { mount, flushSync, tick } from 'svelte'
import { expectNoA11yViolations } from '#lib/test-a11y.js'
import ServersPinHintToastContent from './ServersPinHintToastContent.svelte'

/** Whether the switcher's favorites section opens unfolded, as the setting remembers it. */
let switcherFavoritesExpanded = false

vi.mock('#lib/settings/reactive-settings.svelte.js', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  getFileSizeFormat: () => 'binary',
  formatFileSize: (n: number) => `${String(n)} B`,
  getFileSizeUnit: () => 'bytes',
  getNetworkEnabled: () => true,
  // VolumeBreadcrumb's `onMount` prefetches the generic folder icon with this flag.
  getUseAppIconsForDocuments: () => false,
  // `volume-capabilities` reads it to classify a `.git`-portal path, which the favorites
  // menu's add row asks about.
  getShowVirtualGitPortal: () => false,
  getSwitcherFavoritesExpanded: () => switcherFavoritesExpanded,
}))

vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  resolvePathVolume: vi.fn(() => Promise.resolve({ volume: { id: 'root', path: '/' } })),
  upgradeToSmbVolume: vi.fn(() => Promise.resolve({ status: 'success' })),
  removeFavorite: vi.fn(() => Promise.resolve()),
  renameFavorite: vi.fn(() => Promise.resolve()),
  reorderFavorites: vi.fn(() => Promise.resolve()),
  stripFavoritePrefix: (id: string) => (id.startsWith('fav-') ? id.slice(4) : id),
  onVolumeContextAction: vi.fn(() => Promise.resolve(() => {})),
  // The switcher fetches disk space on open; nothing to show keeps the rows plain.
  getVolumeSpace: vi.fn(() => Promise.resolve(null)),
  addFavorite: vi.fn(() => Promise.resolve()),
  trackEvent: vi.fn(() => Promise.resolve()),
}))

vi.mock('#lib/stores/volume-store.svelte.js', () => ({
  getVolumes: () => [
    // Two favorites, so the menu renders its number column and its reorderable section.
    { id: 'fav-1', name: 'Documents', path: '/Users/test/Documents', category: 'favorite', isEjectable: false },
    { id: 'fav-2', name: 'Downloads', path: '/Users/test/Downloads', category: 'favorite', isEjectable: false },
    { id: 'root', name: 'Macintosh HD', path: '/', category: 'main_volume', isEjectable: false },
    { id: 'ext', name: 'External', path: '/Volumes/External', category: 'attached_volume', isEjectable: true },
  ],
  getRowShortcuts: () => ({}),
  getVolumesTimedOut: () => false,
  isVolumesRefreshing: () => false,
  isVolumeRetryFailed: () => false,
  requestVolumeRefresh: vi.fn(),
}))

vi.mock('#lib/ui/toast/index.js', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  addToast: vi.fn(() => 'toast-id'),
  dismissToast: vi.fn(),
}))

// Stub the icon cache so the `onMount` prefetch doesn't reach into `#lib/tauri-commands`
// for a `getIcons` call. Same shape as `navigation/volume-breadcrumb.test.ts`.
vi.mock('#lib/icon-cache.js', async (importOriginal) => {
  const { writable } = await import('svelte/store')
  return {
    ...(await importOriginal<Record<string, unknown>>()),
    getCachedIcon: vi.fn().mockReturnValue('/icons/dir.png'),
    iconCacheVersion: writable(0),
    prefetchIcons: vi.fn().mockResolvedValue(undefined),
  }
})

import DriveStatusButton from './DriveStatusButton.svelte'
import DriveStatusFactLine from './DriveStatusFactLine.svelte'
import DriveStatusGlyph from './DriveStatusGlyph.svelte'
import DetachButton from './DetachButton.svelte'
import FavoritesMenu from './FavoritesMenu.svelte'
import VolumeBreadcrumb from './VolumeBreadcrumb.svelte'
import VolumeChooserMenu from './VolumeChooserMenu.svelte'
import FavoriteRowLabel from './FavoriteRowLabel.svelte'
import RowShortcutField from './RowShortcutField.svelte'
import type { RowLetters } from './row-letters.svelte'
import VolumeSpaceLine from './VolumeSpaceLine.svelte'
import BreadcrumbPath from './BreadcrumbPath.svelte'
import { SvelteMap, SvelteSet } from 'svelte/reactivity'
import type { SpaceInfo } from '#lib/tauri-commands/index.js'
import type { VolumeInfo } from '../types'
import type { FavoritesMenuController } from './favorites-menu.svelte'
import type { VolumeSpaceManager } from './volume-space-manager.svelte'
import { outdatedIndex, stubStatuses, testDriveStatus, testIndexFacts } from './test-drive-statuses.svelte'
import type { DriveStatus, DriveStatusFacts } from './drive-status'

// These components share one jsdom document, an open menu portals out of its
// container, and axe resolves ARIA id references document-wide. Clearing between
// tests keeps each audit looking at its own container only.
afterEach(() => {
  document.body.innerHTML = ''
})

/**
 * Tier 3 a11y tests for `VolumeBreadcrumb.svelte`.
 *
 * The volume selector breadcrumb + dropdown. Only the closed state is
 * audited here; the open dropdown uses lots of CSS positioning that
 * axe doesn't reason about correctly in jsdom. Volume-store and Tauri
 * IPC are stubbed.
 */
describe('VolumeBreadcrumb a11y', () => {
  it('closed breadcrumb (local volume) has no a11y violations', async () => {
    const target = document.createElement('div')
    document.body.appendChild(target)
    mount(VolumeBreadcrumb, {
      target,
      props: {
        paneId: 'left' as const,
        volumeId: 'root',
        currentPath: '/Users/test',
        containingVolumeId: 'root',
        statuses: stubStatuses(),
      },
    })
    await tick()
    await expectNoA11yViolations(target)
  })

  it('closed breadcrumb (network virtual volume) has no a11y violations', async () => {
    const target = document.createElement('div')
    document.body.appendChild(target)
    mount(VolumeBreadcrumb, {
      target,
      props: {
        paneId: 'left' as const,
        volumeId: 'network',
        currentPath: 'smb://',
        containingVolumeId: null,
        statuses: stubStatuses(),
      },
    })
    await tick()
    await expectNoA11yViolations(target)
  })
})

/**
 * Tier 3 a11y for `DriveStatusButton.svelte` and its menu's `DriveStatusFactLine.svelte`. The menu
 * portals to the body, so an open one is audited on the document.
 */
describe('DriveStatusButton a11y', () => {
  const volume: VolumeInfo = {
    id: 'volumes-backup',
    name: 'Backup SSD',
    path: '/Volumes/Backup SSD',
    category: 'attached_volume',
    isEjectable: true,
  }

  it.each<[string, Partial<DriveStatusFacts>]>([
    ['fine', { index: testIndexFacts({}) }],
    ['a clock', { index: outdatedIndex(2) }],
    ['an outdated index past the week', { index: outdatedIndex(12) }],
    [
      'signed out',
      {
        connection: {
          state: 'needs_sign_in',
          hasOsMountFallback: false,
          cycle: null,
          wantsDirect: true,
          canSignIn: true,
        },
      },
    ],
    ['indexing', { index: testIndexFacts({ freshness: 'scanning' }, { run: 'firstScan' }) }],
    ['indexing off', { index: testIndexFacts({ enabled: false, freshness: null }) }],
  ])('has no violations, closed or open: %s', async (_label, facts) => {
    const target = document.createElement('div')
    document.body.appendChild(target)
    const status = testDriveStatus(volume.name, facts)
    mount(DriveStatusButton, {
      target,
      props: {
        volume,
        statuses: stubStatuses({ statusOf: () => status }),
        compact: false,
        pane: {
          getVolumeId: () => volume.id,
          getVolumePath: () => volume.path,
          getCurrentPath: () => volume.path,
          enter: () => Promise.resolve(),
        },
        isFocused: () => true,
        onOpenChange: () => {},
      },
    })
    flushSync()
    await expectNoA11yViolations(target)
    target.querySelector('button')?.click()
    flushSync()
    await tick()
    await tick()
    expect(document.querySelector('[data-menu]')).not.toBeNull()
    await expectNoA11yViolations(document.body)
  })

  it('a glyph alone, still or spinning, has no violations', async () => {
    const target = document.createElement('div')
    document.body.appendChild(target)
    mount(DriveStatusGlyph, { target, props: { glyph: 'clock', size: 12 } })
    mount(DriveStatusGlyph, { target, props: { glyph: 'spinner', size: 12 } })
    await tick()
    expect(target.childElementCount).toBeGreaterThan(0)
    await expectNoA11yViolations(target)
  })

  it('a fact line alone has no violations', async () => {
    const target = document.createElement('div')
    document.body.appendChild(target)
    const fact = testDriveStatus(volume.name, { index: outdatedIndex(12) })?.menu[0]
    if (!fact) throw new Error('an indexed drive has a line')
    mount(DriveStatusFactLine, { target, props: { fact, volumeId: volume.id, driveName: volume.name } })
    await tick()
    expect(target.textContent).toContain('Outdated')
    await expectNoA11yViolations(target)
  })
})

/** Tier 3 a11y for `ServersPinHintToastContent.svelte`. */
describe('ServersPinHintToastContent a11y', () => {
  it('has no a11y violations', async () => {
    const target = document.createElement('div')
    document.body.appendChild(target)
    mount(ServersPinHintToastContent, { target, props: { toastId: 'pin-hint' } })
    await tick()
    await expectNoA11yViolations(target)
  })
})

/**
 * Tier 3 a11y for the three row/chip pieces the chip and the switcher share, and for the
 * switcher's list itself. The list is the house `Menu`, so its surface rules are audited in
 * `#lib/ui/overlays.a11y.test.ts`; what's audited here is what THIS consumer puts in a row.
 */
describe('switcher row pieces a11y', () => {
  /** A container in the document, since axe resolves ARIA references document-wide. */
  function hostElement(): HTMLDivElement {
    const target = document.createElement('div')
    document.body.appendChild(target)
    return target
  }

  it('the detach button has no violations, idle and while ejecting', async () => {
    const target = hostElement()
    mount(DetachButton, {
      target,
      props: { label: 'Eject Backup', icon: 'eject', disabled: false, ejecting: false, onclick: () => {} },
    })
    await tick()
    expect(target.querySelector('button')?.getAttribute('aria-label')).toBe('Eject Backup')
    await expectNoA11yViolations(target)

    document.body.innerHTML = ''
    const ejecting = hostElement()
    mount(DetachButton, {
      target: ejecting,
      props: { label: 'Ejecting Backup…', icon: 'eject', disabled: true, ejecting: true, onclick: () => {} },
    })
    await tick()
    await expectNoA11yViolations(ejecting)
  })
})

/**
 * Tier 3 a11y for `VolumeChooserMenu.svelte`, OPEN: the rows it builds carry a checkmark, an
 * icon, a label, and a trailing cluster, and the menu portals out of its container — so the
 * audit looks at the whole document.
 */
describe('VolumeChooserMenu a11y', () => {
  // Folded, the favorites section is one disclosure row (`aria-expanded`); unfolded, its
  // favorite rows sit in the same group under it, with their own submenus.
  it.each([
    ['folded', false],
    ['unfolded', true],
  ])('the open list has no a11y violations, favorites section %s', async (_label, expanded) => {
    switcherFavoritesExpanded = expanded
    const target = document.createElement('div')
    document.body.appendChild(target)
    const anchor = document.createElement('span')
    document.body.appendChild(anchor)
    const instance = mount(VolumeChooserMenu, {
      target,
      props: {
        paneId: 'left' as const,
        volumeId: 'root',
        currentPath: '/',
        containingVolumeId: 'root',
        statuses: stubStatuses(),
        getAnchor: () => anchor,
        getChipCluster: () => anchor,
        onSwitchPane: () => {},
        onShowFavorites: () => {},
        onOpenChange: () => {},
      },
    }) as unknown as { open: () => void }
    flushSync()
    instance.open()
    // The surface portals itself into `document.body`, which lands a beat after the open.
    await vi.waitFor(() => {
      expect(document.querySelector('[data-menu-row="root"]')).not.toBeNull()
    })
    expect(document.querySelector('[data-menu-row="fav-1"]') !== null).toBe(expanded)
    await expectNoA11yViolations(document.body)

    if (expanded) {
      // A favorite's submenu, entered by the pointer: it takes focus and names its cursor row.
      document
        .querySelector('[data-menu-row="fav-1"]')
        ?.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }))
      await vi.waitFor(() => {
        expect(document.querySelector('[data-menu-submenu] [data-menu-row]')).not.toBeNull()
      })
      document
        .querySelector('[data-menu-submenu] [data-menu-row]:not([data-disabled])')
        ?.dispatchEvent(new MouseEvent('mouseover', { bubbles: true }))
      await vi.waitFor(() => {
        expect(document.activeElement?.hasAttribute('data-menu-submenu')).toBe(true)
      })
      await expectNoA11yViolations(document.body)
    }
    switcherFavoritesExpanded = false
  })
})

/**
 * Tier 3 a11y for `FavoritesMenu.svelte`, OPEN. Its rows carry a leading number column the
 * switcher's don't, announced through `aria-keyshortcuts`, and the last row is deliberately
 * DISABLED here (the pane's folder is already a favorite), which is the state most likely to
 * announce as an unlabelled dead end. It portals out of its container, so the audit looks at
 * the whole document.
 */
describe('FavoritesMenu a11y', () => {
  it('the open menu has no a11y violations, disabled add row included', async () => {
    const target = document.createElement('div')
    document.body.appendChild(target)
    const anchor = document.createElement('span')
    document.body.appendChild(anchor)
    const instance = mount(FavoritesMenu, {
      target,
      props: {
        paneId: 'left' as const,
        volumeId: 'root',
        // The store's first favorite points here, so the `0` row renders disabled with its
        // reason as the tooltip.
        currentPath: '/Users/test/Documents',
        getAnchor: () => anchor,
        getChipCluster: () => anchor,
        onShowVolumes: () => {},
        onSwitchPane: () => {},
        onOpenChange: () => {},
      },
    }) as unknown as { open: (trigger: 'command') => void }
    flushSync()
    instance.open('command')
    // The surface portals itself into `document.body`, which lands a beat after the open.
    await vi.waitFor(() => {
      expect(document.querySelector('[data-menu-row="favorites:add"]')).not.toBeNull()
    })
    expect(document.querySelector('[data-menu-row="favorites:add"][data-disabled]')).not.toBeNull()
    await expectNoA11yViolations(document.body)
  })
})

/**
 * Tier 3 a11y for the pieces a favorite or volume row carries inside both menus: the favorite's
 * label (plain, quiet, and as the rename field), its shortcut capture, and a volume's disk-space
 * line in each of its states. The menus' own blocks above mount them folded away, so each state
 * is audited here directly.
 */
describe('favorite and volume row pieces a11y', () => {
  const favorite: VolumeInfo = {
    id: 'fav-1',
    name: 'Documents',
    path: '/Users/test/Documents',
    category: 'favorite',
    isEjectable: false,
  }

  /** Only what the two row pieces read off the controller; the rest isn't reached. */
  function stubFavorites(state: { renaming?: boolean; dimmed?: boolean }): FavoritesMenuController {
    return {
      renamingFavoriteId: state.renaming ? favorite.id : null,
      renameDraft: favorite.name,
      isDimmed: () => state.dimmed ?? false,
      handleRenameKeyDown: () => {},
      commitRename: () => Promise.resolve(),
    } as unknown as FavoritesMenuController
  }

  function hostElement(): HTMLDivElement {
    const target = document.createElement('div')
    document.body.appendChild(target)
    return target
  }

  it.each<[string, { renaming?: boolean; dimmed?: boolean }]>([
    ['ready', {}],
    ['quiet (a pick connects first)', { dimmed: true }],
    ['renaming', { renaming: true }],
  ])('the favorite label has no violations, %s', async (_label, state) => {
    const target = hostElement()
    mount(FavoriteRowLabel, {
      target,
      props: { favorites: stubFavorites(state), volume: favorite, label: 'Documents' },
    })
    await tick()
    expect(target.querySelector(state.renaming ? 'input' : '.favorite-label')).not.toBeNull()
    await expectNoA11yViolations(target)
  })

  it('the shortcut capture has no violations while setting a shortcut', async () => {
    const target = hostElement()
    // Only what the field reads; the controller itself is `row-letters.svelte.test.ts`'s.
    const letters = {
      editingRowId: 'root',
      letterOf: () => 'C',
      handleKeyDown: () => {},
      cancelEdit: () => {},
    } as unknown as RowLetters
    mount(RowShortcutField, { target, props: { letters, rowId: 'root', name: 'Macintosh HD' } })
    await tick()
    expect(target.querySelector('.row-shortcut-input')?.getAttribute('aria-label')).toContain('Macintosh HD')
    await expectNoA11yViolations(target)
  })

  interface SpaceLineState {
    space?: SpaceInfo
    retrying?: boolean
    timedOut?: boolean
    status?: DriveStatus | null
  }

  /** The status of a drive whose index is past the week, off the real rules: a glyph and words. */
  function outdatedStatus(): DriveStatus | null {
    return testDriveStatus('Macintosh HD', { index: outdatedIndex(19) })
  }

  function stubSpaceManager(state: SpaceLineState): VolumeSpaceManager {
    const volumeSpaceMap = new SvelteMap<string, SpaceInfo>()
    if (state.space) volumeSpaceMap.set('root', state.space)
    return {
      volumeSpaceMap,
      spaceTimedOutSet: new SvelteSet(state.timedOut ? ['root'] : []),
      spaceRetryingSet: new SvelteSet(state.retrying ? ['root'] : []),
      spaceRetryFailedSet: new SvelteSet<string>(),
      spaceRetryAttemptedSet: new SvelteSet<string>(),
      spaceAutoRetryingSet: new SvelteSet<string>(),
      retryVolumeSpace: () => {},
    } as unknown as VolumeSpaceManager
  }

  it.each([
    ['bounded', { space: { kind: 'bounded', totalBytes: 1000, availableBytes: 400, usedBytes: 600 } as SpaceInfo }],
    ['unbounded', { space: { kind: 'unbounded', usedBytes: 600 } as SpaceInfo }],
    ['retrying', { retrying: true }],
    ['timed out', { timedOut: true }],
    ['with what its drive is doing', { retrying: true, status: outdatedStatus() }],
    ['with only what its drive is doing', { status: outdatedStatus() }],
  ])('the disk-space line has no violations, %s', async (_label, state: SpaceLineState) => {
    const target = hostElement()
    const volume: VolumeInfo = {
      id: 'root',
      name: 'Macintosh HD',
      path: '/',
      category: 'main_volume',
      isEjectable: false,
    }
    mount(VolumeSpaceLine, { target, props: { volume, spaceManager: stubSpaceManager(state), status: state.status } })
    await tick()
    expect(target.querySelector('.volume-space-info')).not.toBeNull()
    await expectNoA11yViolations(target)
  })
})

/**
 * The path as the location bar draws it, shared with the Synchronize folders dialog: clickable
 * ancestors (the location bar) and a read-only path (the dialog, no `onSegmentClick`).
 */
describe('BreadcrumbPath a11y', () => {
  const segments = [
    { text: 'Users', gitPortal: false, target: '/Users' },
    { text: 'test_user_1', gitPortal: false, target: '/Users/test_user_1' },
    { text: 'Pictures', gitPortal: false, target: null },
  ]

  function hostElement(): HTMLDivElement {
    const target = document.createElement('div')
    document.body.appendChild(target)
    return target
  }

  it('a path with clickable ancestors has no violations', async () => {
    const target = hostElement()
    mount(BreadcrumbPath, { target, props: { segments, separator: '/', onSegmentClick: () => {} } })
    await tick()
    expect(target.querySelectorAll('button').length).toBeGreaterThan(0)
    await expectNoA11yViolations(target)
  })

  it('a read-only path has no violations', async () => {
    const target = hostElement()
    mount(BreadcrumbPath, { target, props: { segments, separator: '/' } })
    await tick()
    expect(target.querySelector('button')).toBeNull()
    await expectNoA11yViolations(target)
  })
})
