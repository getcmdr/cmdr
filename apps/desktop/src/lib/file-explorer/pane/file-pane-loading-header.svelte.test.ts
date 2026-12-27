/**
 * The column header stays put while a folder loads.
 *
 * A load that outlasts the 100 ms grace period swaps the rows for the loading
 * view. It used to swap the WHOLE list, header included, so entering a folder on
 * a slow volume (a GCS bucket, a busy share) made Name / Ext / Size / Modified
 * blink out for a split second in both view modes.
 *
 * Plus whose tint the pane wears, and what a pane lets go of when search results replace the folder it showed or was loading.
 */
import { describe, it, expect, vi } from 'vitest'
import { flushSync, mount, unmount } from 'svelte'
import FilePane from './FilePane.svelte'
import { LISTING_LOADING_DELAY_MS } from './listing/listing-presentation.svelte'
import { WAIT_REVEAL_AFTER_MS } from '#lib/ui/wait-reveal.js'
import { waitForUpdates, useMountTarget, type ListenRecorder } from './integration-test-utils'
import type { SearchResultEntry } from '#lib/ipc/bindings.js'
import {
  appendSnapshotEntries,
  getOrCreate,
  replaceSnapshotEntries,
  type SearchSnapshot,
} from '#lib/search/snapshot-store.svelte.js'
import type { FilePaneAPI } from './types'
import { readFileSync } from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const here = path.dirname(fileURLToPath(import.meta.url))

// ============================================================================
// Mock setup (must be in each test file: Vitest hoists vi.mock calls)
// ============================================================================

const events = vi.hoisted(() => ({ recorder: null as ListenRecorder | null }))
/** Each load's start; a test decides per load whether it ever answers. */
const listDirectoryStartMock = vi.hoisted(() => vi.fn())
const listDirectoryEndMock = vi.hoisted(() => vi.fn(() => Promise.resolve()))
/** The volume the backend says holds the pane's path, and each volume's own color. */
const place = vi.hoisted(() => ({
  root: { id: 'root', name: 'Macintosh HD', path: '/', category: 'main_volume', isEjectable: false },
  cloud: { id: 'cloud-test', name: 'Test cloud', path: '/cloud', category: 'cloud_drive', isEjectable: false },
  containing: 'root' as 'root' | 'cloud',
  colors: new Map<string, string>(),
}))
/** What the pane heard of folder changes with: a test sends a diff through it. */
const diffs = vi.hoisted(() => ({ send: null as ((diff: unknown) => void) | null }))

vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => {
  const { createListenRecorder } = await import('./integration-test-utils')
  const recorder = createListenRecorder()
  events.recorder = recorder
  return {
    ...(await importOriginal<typeof import('#lib/tauri-commands/index.js')>()),
    listDirectoryStart: listDirectoryStartMock,
    cancelListing: vi.fn().mockResolvedValue(undefined),
    listDirectoryEnd: listDirectoryEndMock,
    onListingGone: vi.fn(() => () => {}),
    keepListingsAlive: vi.fn().mockResolvedValue([]),
    getFileRange: vi.fn().mockResolvedValue([]),
    getFileAt: vi.fn().mockResolvedValue(null),
    findFileIndex: vi.fn().mockResolvedValue(null),
    getTotalCount: vi.fn().mockResolvedValue(0),
    getListingStats: vi.fn().mockResolvedValue({ data: null, timedOut: false }),
    setListingIncludeHidden: vi
      .fn()
      .mockResolvedValue({ sequence: 0, totalCount: 0, newCursorIndex: null, newSelection: null }),
    getSyncStatus: vi.fn().mockResolvedValue({ data: {}, timedOut: false }),
    onMediaEnrichProgress: vi.fn().mockResolvedValue(() => {}),
    onMediaEnrichTerminal: vi.fn().mockResolvedValue(() => {}),
    listen: recorder.listen,
    ...recorder.listingWrappers,
    showFileContextMenu: vi.fn().mockResolvedValue(undefined),
    updateMenuContext: vi.fn().mockResolvedValue(undefined),
    updateServicesSelection: vi.fn().mockResolvedValue(undefined),
    updateSelectSameKindMenu: vi.fn().mockResolvedValue(undefined),
    listVolumes: vi.fn().mockResolvedValue({
      data: [{ id: 'root', name: 'Macintosh HD', path: '/', category: 'main_volume', isEjectable: false }],
      timedOut: false,
      shortcuts: {},
    }),
    resolvePathVolume: vi.fn(() => Promise.resolve({ volume: place[place.containing], timedOut: false })),
    getDefaultVolumeId: vi.fn().mockResolvedValue('root'),
    getVolumeSpace: vi.fn().mockResolvedValue({ data: null, timedOut: false }),
    refreshListing: vi.fn().mockResolvedValue({ data: null, timedOut: false }),
    getIcons: vi.fn().mockResolvedValue({ data: {}, timedOut: false }),
    refreshDirectoryIcons: vi.fn().mockResolvedValue({ data: {}, timedOut: false }),
    DEFAULT_VOLUME_ID: 'root',
    listNetworkHosts: vi.fn().mockResolvedValue([]),
    setServersViewShown: vi.fn().mockResolvedValue(undefined),
    getNetworkDiscoveryState: vi.fn().mockResolvedValue('idle'),
    resolveNetworkHost: vi.fn().mockResolvedValue(null),
    listMtpDevices: vi.fn().mockResolvedValue([]),
    onMtpDeviceConnected: vi.fn().mockResolvedValue(() => {}),
    onMtpDeviceDisconnected: vi.fn().mockResolvedValue(() => {}),
    onVolumeSpaceChanged: vi.fn().mockResolvedValue(() => {}),
    onWriteSourceItemsDone: vi.fn().mockResolvedValue(() => {}),
    onDirectoryDiff: vi.fn((hear: (diff: unknown) => void) => {
      diffs.send = hear
      return Promise.resolve(() => {})
    }),
    onDirectoryDeleted: vi.fn().mockResolvedValue(() => {}),
    onListingRespelled: vi.fn().mockResolvedValue(() => {}),
    onMtpExclusiveAccessError: vi.fn().mockResolvedValue(() => {}),
    onMtpPermissionError: vi.fn().mockResolvedValue(() => {}),
    onVolumeContextAction: vi.fn().mockResolvedValue(() => {}),
    notifyDialogOpened: vi.fn().mockResolvedValue(undefined),
    notifyDialogClosed: vi.fn().mockResolvedValue(undefined),
    watchVolumeSpace: vi.fn((_pane: string, key: string, root: string) => Promise.resolve({ key, root })),
    unwatchVolumeSpace: vi.fn().mockResolvedValue(undefined),
  }
})

vi.mock('#lib/icon-cache.js', async (importOriginal) => {
  const { writable } = await import('svelte/store')
  return {
    ...(await importOriginal<typeof import('#lib/icon-cache.js')>()),
    getCachedIcon: vi.fn().mockReturnValue('/icons/file.png'),
    getCachedCustomFolderIcon: () => undefined,
    iconCacheVersion: writable(0),
    prefetchIcons: vi.fn().mockResolvedValue(undefined),
    prefetchCustomFolderIcons: vi.fn().mockResolvedValue(undefined),
    evictPerPathIconsForDir: vi.fn(),
  }
})

vi.mock('#lib/settings/reactive-settings.svelte.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('#lib/settings/reactive-settings.svelte.js')>()),
  getRowHeight: vi.fn().mockReturnValue(24),
  getUseAppIconsForDocuments: vi.fn().mockReturnValue(true),
  getNetworkEnabled: vi.fn().mockReturnValue(true),
  getMediaIndexEnabled: vi.fn().mockReturnValue(false),
  getMediaIndexShowFileStatusIcons: vi.fn().mockReturnValue(false),
  getShowVirtualGitPortal: vi.fn().mockReturnValue(true),
}))

vi.mock('./volume/volume-tint.svelte', async (importOriginal) => ({
  ...(await importOriginal<typeof import('./volume/volume-tint.svelte')>()),
  getPaneTintBg: (volumeId: string) => place.colors.get(volumeId) ?? null,
  getPaneTintName: (volumeId: string) => place.colors.get(volumeId) ?? null,
}))

vi.mock('#lib/drag-drop', () => ({ startDragTracking: vi.fn() }))

vi.mock('#lib/stores/volume-store.svelte.js', () => ({
  getVolumes: vi.fn(() => [place.root, place.cloud]),
  getRowShortcuts: () => ({}),
  getVolumesTimedOut: vi.fn().mockReturnValue(false),
  isVolumesRefreshing: vi.fn().mockReturnValue(false),
  isVolumeRetryFailed: vi.fn().mockReturnValue(false),
  requestVolumeRefresh: vi.fn(),
  initVolumeStore: vi.fn().mockResolvedValue(undefined),
  cleanupVolumeStore: vi.fn(),
}))

// ============================================================================

/** A start that never answers: the pane stays in its loading state for as long as the test looks. */
function hangEveryLoad(): void {
  listDirectoryStartMock.mockImplementation(() => new Promise(() => {}))
}

/** The listing id the pane minted for its most recent load (the start's sixth argument). */
function lastListingId(): string {
  const calls = listDirectoryStartMock.mock.calls
  return calls[calls.length - 1][5] as string
}

/** Whether the column header is on screen, by its Name column (the label also carries the sort caret). */
function showsHeader(target: HTMLElement): boolean {
  return [...target.querySelectorAll('.header-row .sortable-header')].some((el) =>
    el.textContent.trim().startsWith('Name'),
  )
}

describe('FilePane column header during a load', () => {
  const { getTarget } = useMountTarget()

  for (const viewMode of ['full', 'brief'] as const) {
    it(`keeps the ${viewMode} header while a folder outlasts the grace period`, async () => {
      // The first folder lands, so there are settled rows; the second one hangs.
      listDirectoryStartMock.mockImplementation((_v, _p, _h, _sb, _so, listingId: string) =>
        Promise.resolve({ listingId, status: { status: 'loading' } }),
      )
      const props = $state({
        initialPath: '/first',
        volumeId: 'root',
        volumePath: '/',
        isFocused: true,
        showHiddenFiles: true,
        viewMode,
      })
      const component = mount(FilePane, { target: getTarget(), props })
      const pane = component as unknown as FilePaneAPI
      await waitForUpdates()
      events.recorder?.fireListingEvent('listing-complete', {
        listingId: lastListingId(),
        totalCount: 3,
        volumeRoot: '/',
      })
      await waitForUpdates()
      expect(pane.isLoading()).toBe(false)
      expect(showsHeader(getTarget())).toBe(true)

      hangEveryLoad()
      props.initialPath = '/slow'
      flushSync()
      await waitForUpdates(LISTING_LOADING_DELAY_MS + 50)

      expect(pane.isLoading()).toBe(true)
      const face = getTarget().querySelector<HTMLElement>('.loading-container')
      expect(face, 'the loading view covers the rows at the grace period').toBeTruthy()
      // ...but its face waits for the shared reveal, 800 ms into the load (`wait-reveal.ts`).
      expect(face?.classList.contains('wait-reveal')).toBe(true)
      expect(face?.getAttribute('style')).toContain(
        `--transition-wait-reveal-delay: ${String(WAIT_REVEAL_AFTER_MS - LISTING_LOADING_DELAY_MS)}ms`,
      )
      expect(showsHeader(getTarget()), 'the header stays').toBe(true)
      await unmount(component)
    })
  }

  it('says how many files an archive leaves out in one line, and nothing for one that shows them all', async () => {
    listDirectoryStartMock.mockImplementation((_v, _p, _h, _sb, _so, listingId: string) =>
      Promise.resolve({ listingId, status: { status: 'loading' } }),
    )
    const props = $state({
      initialPath: '/a.zip',
      volumeId: 'root',
      volumePath: '/',
      isFocused: true,
      showHiddenFiles: true,
      viewMode: 'full' as const,
    })
    const component = mount(FilePane, { target: getTarget(), props })
    const lands = async (unlistedCount: number) => {
      await waitForUpdates()
      const landed = { listingId: lastListingId(), totalCount: 1, hiddenCount: 0, unlistedCount, volumeRoot: '/a.zip' }
      events.recorder?.fireListingEvent('listing-complete', landed)
      await waitForUpdates()
      return [...getTarget().querySelectorAll('[data-pane-note]')].map((note) => note.textContent.trim())
    }
    const line = '2 files in this archive aren’t listed: their names can’t be shown safely.'
    expect(await lands(2)).toEqual([line])
    // Spoken on arrival too: a screen reader sits in the list, below the line.
    await vi.waitFor(() => {
      expect(getTarget().querySelector('[data-pane-announcer]')?.textContent).toContain(line)
    })

    props.initialPath = '/b.zip'
    flushSync()
    expect(await lands(0)).toEqual([])
    await unmount(component)
  })

  it('shows the header from the very first load, with no settled rows yet', async () => {
    hangEveryLoad()
    const component = mount(FilePane, {
      target: getTarget(),
      props: {
        initialPath: '/slow',
        volumeId: 'root',
        volumePath: '/',
        isFocused: true,
        showHiddenFiles: true,
        viewMode: 'full',
      },
    })
    const pane = component as unknown as FilePaneAPI
    await waitForUpdates(LISTING_LOADING_DELAY_MS + 50)

    expect(pane.isLoading()).toBe(true)
    expect(getTarget().querySelector('.loading-container')).toBeTruthy()
    expect(showsHeader(getTarget())).toBe(true)
    // No settled rows means nothing to call empty: the loading view says what's happening.
    expect(getTarget().querySelector('.empty-folder-state')).toBeNull()
    await unmount(component)
  })
})

/**
 * Regression anchor (dev log 2026-11-25, 13:30:03, a 760 ms SMB listing): the loading view's
 * cover hid the whole scroller with `visibility: hidden`, the focused listbox inside it went
 * with it, and WebKit dropped focus to `<body>`: arrows and Escape (cancel the load) went
 * nowhere. The listbox now stays visible and focused under the cover while its ROWS hide,
 * and it says it's busy instead of pointing at a row nobody can see.
 */
describe('FilePane focus under the loading view', () => {
  const { getTarget } = useMountTarget()

  for (const viewMode of ['full', 'brief'] as const) {
    it(`keeps the ${viewMode} list mounted and busy, with no hidden cursor row, while a load is covered`, async () => {
      listDirectoryStartMock.mockImplementation((_v, _p, _h, _sb, _so, listingId: string) =>
        Promise.resolve({ listingId, status: { status: 'loading' } }),
      )
      const props = $state({
        initialPath: '/first',
        volumeId: 'root',
        volumePath: '/',
        isFocused: true,
        showHiddenFiles: true,
        viewMode,
      })
      const component = mount(FilePane, { target: getTarget(), props })
      await waitForUpdates()
      events.recorder?.fireListingEvent('listing-complete', {
        listingId: lastListingId(),
        totalCount: 3,
        volumeRoot: '/',
      })
      await waitForUpdates()

      hangEveryLoad()
      props.initialPath = '/slow'
      flushSync()
      await waitForUpdates(LISTING_LOADING_DELAY_MS + 50)

      expect(getTarget().querySelector('.loading-container'), 'the loading view shows').toBeTruthy()
      const listbox = getTarget().querySelector<HTMLElement>('[role="listbox"]')
      expect(listbox, 'the listbox stays mounted under the cover').toBeTruthy()
      expect(listbox?.getAttribute('aria-busy')).toBe('true')
      expect(listbox?.hasAttribute('aria-activedescendant'), 'no hidden row as the active one').toBe(false)
      await unmount(component)
    })
  }

  // Scoped CSS never reaches the test DOM, so the hiding rule is pinned at the source: the
  // cover hides the rows, and puts the focused listbox itself back to visible.
  it.each(['BriefList.svelte', 'FullList.svelte'])('%s hides the rows under the cover, never the listbox', (file) => {
    const source = readFileSync(path.join(here, '../views', file), 'utf8')
    expect(source).toMatch(/\.is-covered \.listbox-region \{\s*visibility: visible;/)
    expect(source).toMatch(/\.is-covered \.listbox-region > :global\(\*\) \{\s*visibility: hidden;/)
  })
})

/**
 * Search results opened over a folder keep the pane, so what was the folder's has to go: its row
 * numbers name other files among the results. A selection carried over, or shifted by a change in
 * the folder nobody sees any more, is a delete on files nobody picked.
 */
describe('FilePane when search results replace the folder', () => {
  const { getTarget } = useMountTarget()

  async function openResultsOverFolder(landed: boolean) {
    listDirectoryStartMock.mockImplementation((_v, _p, _h, _sb, _so, listingId: string) =>
      Promise.resolve({ listingId, status: { status: 'loading' } }),
    )
    const props = $state({
      paneId: 'left' as const,
      initialPath: '/first',
      volumeId: 'root',
      volumePath: '/',
      isFocused: true,
      showHiddenFiles: true,
      viewMode: 'full' as const,
    })
    const component = mount(FilePane, { target: getTarget(), props })
    const pane = component as unknown as FilePaneAPI
    await waitForUpdates()
    const folderListing = lastListingId()
    if (landed) {
      events.recorder?.fireListingEvent('listing-complete', {
        listingId: folderListing,
        totalCount: 5,
        volumeRoot: '/',
      })
      await waitForUpdates()
      pane.setSelectedIndices([2, 3])
    }
    const loadSettled = pane.whenLoadSettles()
    props.initialPath = 'search-results://sr-1'
    props.volumeId = 'search-results'
    props.volumePath = 'search-results://sr-1'
    flushSync()
    await waitForUpdates()
    return { component, pane, folderListing, loadSettled }
  }

  it("ends the folder's listing and drops its selection", async () => {
    const { component, pane, folderListing } = await openResultsOverFolder(true)
    expect(pane.getSelectedIndices()).toEqual([])
    expect(pane.getListingId()).toBe('')
    expect(listDirectoryEndMock).toHaveBeenCalledWith(folderListing)
    await unmount(component)
  })

  it('never shifts a selection among the results by a change in the folder', async () => {
    const { component, pane, folderListing } = await openResultsOverFolder(true)
    pane.setSelectedIndices([1])
    const added = { type: 'add', index: 0, entry: { name: 'aardvark.txt', path: '/first/aardvark.txt' } }
    const batch = {
      fromSequence: 0,
      sequence: 1,
      totalCount: 6,
      hiddenCount: 0,
      changes: [added],
      effectiveSortBy: null,
    }
    diffs.send?.({ listingId: folderListing, batches: [batch] })
    await waitForUpdates()
    expect(pane.getSelectedIndices()).toEqual([1])
    await unmount(component)
  })

  // #2284: an agent passes the revision back with a row number, and row 0 is another file after this.
  it('gives the rows a new revision when a result on screen moves, and none for a cursor move or one more result', async () => {
    const entry = (name: string): SearchResultEntry => ({
      name,
      path: `/${name}`,
      parentPath: '/',
      isDirectory: false,
      size: 1,
      modifiedAt: 1_700_000_000,
      iconId: 'ext:txt',
      shownSize: { logical: null, physical: null, smart: null, onDiskDiffers: false },
    })
    getOrCreate('sr-1', { id: 'sr-1', entries: [entry('a.txt')], totalCount: 1, label: 'x' } as SearchSnapshot)
    const { component, pane } = await openResultsOverFolder(true)
    const revision = () => pane.getRowState().getRevision()
    const before = revision()
    await pane.setCursorIndex(0)
    pane.setSelectedIndices([0])
    appendSnapshotEntries('sr-1', [entry('c.txt')], 2)
    expect(revision()).toBe(before)
    replaceSnapshotEntries('sr-1', [entry('b.txt'), entry('a.txt'), entry('c.txt')], 3)
    expect(revision()).not.toBe(before)
    await unmount(component)
  })

  it('stops a load still on its way, and answers whoever waited for it', async () => {
    const { component, pane, loadSettled } = await openResultsOverFolder(false)
    await expect(loadSettled).resolves.toBeUndefined()
    expect(pane.isLoading()).toBe(false)
    await unmount(component)
  })
})

/**
 * The tint is the one of the volume the path bar names (#1616). A cloud folder is on the boot
 * disk, so the pane's own `volumeId` can say `root` while the path bar says the cloud.
 */
describe('FilePane tint', () => {
  const { getTarget } = useMountTarget()

  async function tintAt(path: string, containing: 'root' | 'cloud'): Promise<string | null | undefined> {
    hangEveryLoad()
    place.containing = containing
    place.colors = new Map([
      ['root', 'green'],
      ['cloud-test', 'purple'],
    ])
    const component = mount(FilePane, {
      target: getTarget(),
      props: {
        initialPath: path,
        volumeId: 'root',
        volumePath: '/',
        isFocused: true,
        showHiddenFiles: true,
        viewMode: 'full',
      },
    })
    await waitForUpdates()
    const tint = getTarget().querySelector('.file-pane')?.getAttribute('data-pane-tint')
    await unmount(component)
    return tint
  }

  it('is the pane’s own volume’s in a folder of that volume', async () => {
    expect(await tintAt('/projects', 'root')).toBe('green')
  })

  it('is the cloud drive’s in a cloud folder reached through the local disk', async () => {
    expect(await tintAt('/cloud/projects', 'cloud')).toBe('purple')
  })
})
