/**
 * Enter and ⌘↓ in a mounted pane with several files selected, the setting on: the wiring `FilePane`
 * owns between the key, the selection, and `opening/selection-open.ts`, whose rules have their own
 * tests. The rows are read by the pane's own row numbers, and every other way of opening a row
 * stays with the one under the cursor.
 */
import { describe, it, expect, vi } from 'vitest'
import { mount, unmount } from 'svelte'
import { installLayoutMock } from '#lib/test-layout.js'
import FilePane from './FilePane.svelte'
import { useMountTarget, type ListenRecorder } from './integration-test-utils'
import type { FilePaneAPI } from './types'
import type { FileEntry } from '../types'
import { explorerState } from './explorer-state.svelte'
import { createInitialTabState } from '../tabs/tab-operations'
import { createTabManager } from '../tabs/tab-state-manager.svelte'

const events = vi.hoisted(() => ({ recorder: null as ListenRecorder | null }))
const listDirectoryStartMock = vi.hoisted(() => vi.fn())
const m = vi.hoisted(() => ({ openFile: vi.fn(), openSelection: vi.fn(), opensSelection: true }))

/** The stub folder's three files. */
const ROWS = vi.hoisted(() =>
  ['alpha.mkv', 'beta.mkv', 'gamma.mkv'].map((name) => ({
    name,
    path: `/stub/${name}`,
    isDirectory: false,
    isSymlink: false,
    size: 1,
    modifiedAt: null,
    iconId: 'file',
    permissions: 0o644,
    owner: '',
    group: '',
    extendedMetadataLoaded: true,
    tags: [],
  })),
)

vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => {
  const { createListenRecorder } = await import('./integration-test-utils')
  const recorder = createListenRecorder()
  events.recorder = recorder
  return {
    ...(await importOriginal<typeof import('#lib/tauri-commands/index.js')>()),
    listDirectoryStart: listDirectoryStartMock,
    openFile: m.openFile,
    openSelection: m.openSelection,
    defaultAppName: vi.fn().mockResolvedValue(null),
    getSelectionEntries: vi.fn((_id: string, _hidden: boolean, rows: number[]) =>
      Promise.resolve(rows.map((row) => ROWS[row]) as unknown as FileEntry[]),
    ),
    cancelListing: vi.fn().mockResolvedValue(undefined),
    listDirectoryEnd: vi.fn().mockResolvedValue(undefined),
    onListingGone: vi.fn(() => () => {}),
    keepListingsAlive: vi.fn().mockResolvedValue([]),
    getFileRange: vi.fn((_id: string, start: number, count: number) =>
      Promise.resolve(ROWS.slice(start, start + count) as unknown as FileEntry[]),
    ),
    getFileAt: vi.fn((_id: string, index: number) => Promise.resolve(ROWS[index] ?? null)),
    findFileIndex: vi.fn().mockResolvedValue(null),
    getTotalCount: vi.fn().mockResolvedValue(ROWS.length),
    getListingStats: vi.fn().mockResolvedValue({
      totalFiles: 0,
      totalDirs: 3,
      totalSize: 0,
      totalPhysicalSize: 0,
      totalSmartSize: 0,
      selectedFiles: null,
      selectedDirs: null,
      selectedSize: null,
      selectedPhysicalSize: null,
      selectedSmartSize: null,
    }),
    setListingIncludeHidden: vi
      .fn()
      .mockResolvedValue({ sequence: 0, totalCount: ROWS.length, newCursorIndex: null, newSelection: null }),
    getSyncStatus: vi.fn().mockResolvedValue({ data: {}, timedOut: false }),
    onMediaEnrichProgress: vi.fn().mockResolvedValue(() => {}),
    onMediaEnrichTerminal: vi.fn().mockResolvedValue(() => {}),
    listen: recorder.listen,
    ...recorder.listingWrappers,
    showFileContextMenu: vi.fn().mockResolvedValue(undefined),
    updateMenuContext: vi.fn().mockResolvedValue(undefined),
    updateServicesSelection: vi.fn().mockResolvedValue(undefined),
    updateSelectSameKindMenu: vi.fn().mockResolvedValue(undefined),
    updateLeftPaneState: vi.fn().mockResolvedValue(undefined),
    updateRightPaneState: vi.fn().mockResolvedValue(undefined),
    listVolumes: vi.fn().mockResolvedValue({ data: [], timedOut: false, shortcuts: {} }),
    resolvePathVolume: vi.fn().mockResolvedValue({ volume: null, timedOut: false }),
    getDefaultVolumeId: vi.fn().mockResolvedValue('root'),
    getVolumeSpace: vi.fn().mockResolvedValue({ data: null, timedOut: false }),
    refreshListing: vi.fn().mockResolvedValue({ data: null, timedOut: false }),
    getIcons: vi.fn().mockResolvedValue({ data: {}, timedOut: false }),
    refreshDirectoryIcons: vi.fn().mockResolvedValue({ data: {}, timedOut: false }),
    DEFAULT_VOLUME_ID: 'root',
    listMtpDevices: vi.fn().mockResolvedValue([]),
    onMtpDeviceConnected: vi.fn().mockResolvedValue(() => {}),
    onMtpDeviceDisconnected: vi.fn().mockResolvedValue(() => {}),
    onVolumeSpaceChanged: vi.fn().mockResolvedValue(() => {}),
    onWriteSourceItemsDone: vi.fn().mockResolvedValue(() => {}),
    onDirectoryDiff: vi.fn().mockResolvedValue(() => {}),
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
  getMediaIndexEnabled: vi.fn().mockReturnValue(false),
  getMediaIndexShowFileStatusIcons: vi.fn().mockReturnValue(false),
}))

vi.mock('#lib/settings/index.js', async (importOriginal) => {
  const actual = await importOriginal<typeof import('#lib/settings/index.js')>()
  return {
    ...actual,
    getSetting: (id: Parameters<typeof actual.getSetting>[0]) =>
      id === 'behavior.enterOpensSelection' ? m.opensSelection : actual.getSetting(id),
  }
})

vi.mock('#lib/drag-drop', () => ({ startDragTracking: vi.fn() }))

vi.mock('#lib/stores/volume-store.svelte.js', () => ({
  getVolumes: vi.fn().mockReturnValue([]),
  getRowShortcuts: () => ({}),
  getVolumesTimedOut: vi.fn().mockReturnValue(false),
  isVolumeListMissing: vi.fn().mockReturnValue(false),
  isVolumesRefreshing: vi.fn().mockReturnValue(false),
  isVolumeRetryFailed: vi.fn().mockReturnValue(false),
  requestVolumeRefresh: vi.fn(),
  initVolumeStore: vi.fn().mockResolvedValue(undefined),
  cleanupVolumeStore: vi.fn(),
}))

function key(k: string, init: KeyboardEventInit = {}): KeyboardEvent {
  return new KeyboardEvent('keydown', { key: k, bubbles: true, cancelable: true, ...init })
}

describe('Enter with several files selected, in a mounted pane', () => {
  const { getTarget } = useMountTarget()

  async function mountPane(): Promise<{ component: Record<string, unknown>; pane: FilePaneAPI }> {
    installLayoutMock({ '[data-file-list-surface]': { clientWidth: 800, clientHeight: 600 } })
    m.openFile.mockResolvedValue(undefined)
    m.openSelection.mockResolvedValue({ opened: 2, stayedClosed: [] })
    listDirectoryStartMock.mockImplementation((_v, _p, _h, _sb, _so, listingId: string) =>
      Promise.resolve({ listingId, status: { status: 'loading' } }),
    )
    explorerState.setTabMgr('left', createTabManager(createInitialTabState('/stub', 'root')))
    const component = mount(FilePane, {
      target: getTarget(),
      props: {
        paneId: 'left',
        initialPath: '/stub',
        volumeId: 'root',
        volumePath: '/stub',
        isFocused: true,
        showHiddenFiles: true,
        viewMode: 'full',
      },
    })
    const pane = component as unknown as FilePaneAPI
    await vi.waitFor(() => {
      expect(listDirectoryStartMock).toHaveBeenCalled()
    })
    events.recorder?.fireListingEvent('listing-complete', {
      listingId: listDirectoryStartMock.mock.calls.at(-1)?.[5] as string,
      totalCount: ROWS.length,
      volumeRoot: '/stub',
    })
    // The rows are drawn, so the cursor has an entry to press Enter on.
    await vi.waitFor(() => {
      expect(getTarget().querySelectorAll('.file-entry')).toHaveLength(ROWS.length)
    })
    return { component: component as Record<string, unknown>, pane }
  }

  it('opens them all through one call, the rows in the pane’s order', async () => {
    m.opensSelection = true
    const { component, pane } = await mountPane()
    await pane.setCursorIndex(2)
    pane.toggleSelectionAtCursor()
    await pane.setCursorIndex(0)
    pane.toggleSelectionAtCursor()
    pane.handleKeyDown(key('Enter'))
    await vi.waitFor(() => {
      expect(m.openSelection).toHaveBeenCalledExactlyOnceWith(['/stub/alpha.mkv', '/stub/gamma.mkv'], 'root')
    })
    expect(m.openFile).not.toHaveBeenCalled()

    // A tool opens the row it asked about, whatever is selected.
    await pane.openCursorItem()
    expect(m.openFile).toHaveBeenCalledExactlyOnceWith('/stub/alpha.mkv', 'root')
    expect(m.openSelection).toHaveBeenCalledOnce()
    await unmount(component)
  })

  // #2192: ⌘↓ on a plain file does what Enter does, like Finder's.
  it('opens them all on Browse inside’s key too', async () => {
    m.opensSelection = true
    const { component, pane } = await mountPane()
    await pane.selectAll()
    await pane.setCursorIndex(1)
    pane.handleKeyDown(key('PageDown', { ctrlKey: true }))
    await vi.waitFor(() => {
      expect(m.openSelection).toHaveBeenCalledExactlyOnceWith(
        ROWS.map((row) => row.path),
        'root',
      )
    })
    expect(m.openFile).not.toHaveBeenCalled()

    // The palette's Browse inside is no key: one row, whatever is selected.
    await pane.browseInsideCursorItem()
    expect(m.openFile).toHaveBeenCalledExactlyOnceWith('/stub/beta.mkv', 'root')
    expect(m.openSelection).toHaveBeenCalledOnce()
    await unmount(component)
  })

  it.each([
    ['Enter', key('Enter')],
    ['Browse inside’s key', key('PageDown', { ctrlKey: true })],
  ])('opens only the file under the cursor on %s with the setting off', async (_name, press) => {
    m.opensSelection = false
    const { component, pane } = await mountPane()
    await pane.selectAll()
    await pane.setCursorIndex(1)
    pane.handleKeyDown(press)
    await vi.waitFor(() => {
      expect(m.openFile).toHaveBeenCalledExactlyOnceWith('/stub/beta.mkv', 'root')
    })
    expect(m.openSelection).not.toHaveBeenCalled()
    await unmount(component)
  })
})
