/**
 * ⌃T's read of the press: the selection when there is one, else the cursor row, only where a
 * tag can be stored, and silent everywhere it can't act.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { openTagEditor as open } from './tag-editor-opener'
import { createPendingPressKeys } from '../pane/file-operations/pending-press-keys'
import { getOrCreate, nextSnapshotId, type SearchSnapshot } from '#lib/search/snapshot-store.svelte.js'
import type { PaneAccess } from '../pane/pane-access'
import type { createDialogState } from '../pane/dialogs/dialog-state.svelte'

const getSelectionSnapshot = vi.fn((..._args: unknown[]) => Promise.resolve({ paths: ['/work/a.txt', '/work/b.txt'] }))

vi.mock('#lib/tauri-commands/index.js', () => ({
  getSelectionSnapshot: (...args: unknown[]) => getSelectionSnapshot(...args),
  asListingLookupError: () => null,
}))

const openTagEditor = (
  panes: PaneAccess,
  state: ReturnType<typeof createDialogState>,
  keys = createPendingPressKeys(),
) => open(panes, state, keys)

function snapshot(id: string, volumeId: string, paths: string[]): SearchSnapshot {
  const entries = paths.map((path) => ({ name: path.slice(path.lastIndexOf('/') + 1), path }))
  return {
    id,
    query: '',
    mode: 'filename',
    filters: {},
    scope: '',
    volumeId,
    caseSensitive: false,
    excludeSystemDirs: false,
    entries: entries as SearchSnapshot['entries'],
    totalCount: entries.length,
    createdAt: 0,
    label: 'Results',
    sort: null,
  }
}

interface FakePane {
  getListingId: () => string
  getSelectedIndices: () => number[]
  getCursorIndex: () => number
  hasParentEntry: () => boolean
  getLastSequence: () => number
  getCursorRowElement: () => HTMLElement | null
}

const row = document.createElement('div')

function pane(overrides: Partial<FakePane> = {}): FakePane {
  return {
    getListingId: () => 'l1',
    getSelectedIndices: () => [],
    getCursorIndex: () => 3,
    hasParentEntry: () => true,
    getLastSequence: () => 7,
    getCursorRowElement: () => row,
    ...overrides,
  }
}

function access(paneRef: FakePane | undefined, overrides: Partial<PaneAccess> = {}): PaneAccess {
  return {
    getFocusedPane: () => 'left',
    getPaneRef: () => paneRef,
    getPaneVolumeId: () => 'root',
    getPanePath: () => '/work',
    getShowHiddenFiles: () => true,
    ...overrides,
  } as unknown as PaneAccess
}

function dialogs() {
  const showTagEditor = vi.fn()
  return { state: { showTagEditor } as unknown as ReturnType<typeof createDialogState>, showTagEditor }
}

describe('openTagEditor', () => {
  beforeEach(() => {
    getSelectionSnapshot.mockClear()
    getSelectionSnapshot.mockImplementation(() => Promise.resolve({ paths: ['/work/a.txt', '/work/b.txt'] }))
  })

  it('opens on the cursor row when nothing is selected, with the cursor mapped past the ".." row', async () => {
    getSelectionSnapshot.mockImplementation(() => Promise.resolve({ paths: ['/work/one.txt'] }))
    const { state, showTagEditor } = dialogs()
    await openTagEditor(access(pane()), state)
    expect(getSelectionSnapshot).toHaveBeenCalledWith('l1', true, [2], 7)
    expect(showTagEditor).toHaveBeenCalledWith({
      anchor: row,
      listingId: 'l1',
      paths: ['/work/one.txt'],
      itemName: 'one.txt',
      volumeId: 'root',
      folderPath: '/work',
      sourcePaneSide: 'left',
    })
  })

  it('opens on the whole selection and leaves the item name out when it holds several', async () => {
    const { state, showTagEditor } = dialogs()
    await openTagEditor(access(pane({ getSelectedIndices: () => [1, 2] }), { getFocusedPane: () => 'right' }), state)
    expect(getSelectionSnapshot).toHaveBeenCalledWith('l1', true, [0, 1], 7)
    expect(showTagEditor).toHaveBeenCalledWith(
      expect.objectContaining({ paths: ['/work/a.txt', '/work/b.txt'], itemName: null, sourcePaneSide: 'right' }),
    )
  })

  it('does nothing without a pane or a listing', async () => {
    const { state, showTagEditor } = dialogs()
    await openTagEditor(access(undefined), state)
    await openTagEditor(access(pane({ getListingId: () => '' })), state)
    expect(showTagEditor).not.toHaveBeenCalled()
    expect(getSelectionSnapshot).not.toHaveBeenCalled()
  })

  it('does nothing where a tag cannot be stored', async () => {
    const { state, showTagEditor } = dialogs()
    await openTagEditor(access(pane(), { getPaneVolumeId: () => 'network' }), state)
    await openTagEditor(access(pane(), { getPanePath: () => '/work/bundle.zip/inner' }), state)
    expect(showTagEditor).not.toHaveBeenCalled()
    expect(getSelectionSnapshot).not.toHaveBeenCalled()
  })

  // The pane there is virtual and stores nothing, so asking it kept the editor shut, without a word.
  it('opens in a search results pane, on the rows, by the drive the files are on', async () => {
    const inResults = (volumeId: string) => {
      const id = nextSnapshotId()
      const rows = ['/work/in/a.txt', '/work/old.zip/b.txt', '/other/c.txt']
      getOrCreate(id, snapshot(id, volumeId, rows))
      return {
        getPaneVolumeId: () => 'search-results',
        getPanePath: () => `search-results://${id}`,
      }
    }
    const noListing = (selected: number[]) => pane({ getListingId: () => '', getSelectedIndices: () => selected })
    const { state, showTagEditor } = dialogs()

    await openTagEditor(access(noListing([0, 1, 2]), inResults('root')), state)
    expect(showTagEditor).toHaveBeenLastCalledWith({
      anchor: row,
      listingId: '',
      paths: ['/work/in/a.txt', '/other/c.txt'],
      itemName: null,
      volumeId: 'root',
      folderPath: '/work/in',
      sourcePaneSide: 'left',
    })

    await openTagEditor(access(pane({ getListingId: () => '', getCursorIndex: () => 2 }), inResults('root')), state)
    expect(showTagEditor).toHaveBeenLastCalledWith(
      expect.objectContaining({ paths: ['/other/c.txt'], itemName: 'c.txt', folderPath: '/other' }),
    )
    expect(showTagEditor).toHaveBeenCalledTimes(2)

    // A phone's files take no tags, wherever they're listed.
    await openTagEditor(access(noListing([0]), inResults('mtp-1')), state)
    expect(showTagEditor).toHaveBeenCalledTimes(2)
    expect(getSelectionSnapshot).not.toHaveBeenCalled()
  })

  it('does nothing when the cursor sits on the ".." row', async () => {
    const { state, showTagEditor } = dialogs()
    await openTagEditor(access(pane({ getCursorIndex: () => 0 })), state)
    expect(showTagEditor).not.toHaveBeenCalled()
  })

  it('does nothing when the read finds no paths', async () => {
    getSelectionSnapshot.mockImplementation(() => Promise.resolve({ paths: [] }))
    const { state, showTagEditor } = dialogs()
    await openTagEditor(access(pane()), state)
    expect(showTagEditor).not.toHaveBeenCalled()
  })

  it('does nothing when the cursor row is not rendered to hang the popover off', async () => {
    const { state, showTagEditor } = dialogs()
    await openTagEditor(access(pane({ getCursorRowElement: () => null })), state)
    expect(showTagEditor).not.toHaveBeenCalled()
  })

  it('bails quietly when reading the selection throws', async () => {
    getSelectionSnapshot.mockImplementation(() => Promise.reject(new Error('boom')))
    const { state, showTagEditor } = dialogs()
    await openTagEditor(access(pane()), state)
    expect(showTagEditor).not.toHaveBeenCalled()
  })

  it('ends on an Escape pressed while it reads the rows, and keeps an Enter from the pane', async () => {
    const { state, showTagEditor } = dialogs()
    const keys = createPendingPressKeys()
    const opening = openTagEditor(access(pane()), state, keys)
    expect(keys.hold(new KeyboardEvent('keydown', { key: 'Enter' }))).toBe(true)
    expect(keys.hold(new KeyboardEvent('keydown', { key: 'Escape' }))).toBe(true)
    await opening
    expect(showTagEditor).not.toHaveBeenCalled()
  })
})
