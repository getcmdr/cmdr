/** Which rows the "Open with" menu opens: the selection, else the cursor row, on a listing and in search results. */
import { beforeEach, describe, expect, it, vi } from 'vitest'

const m = vi.hoisted(() => ({ getSelectionSnapshot: vi.fn() }))
vi.mock('#lib/tauri-commands/index.js', () => ({
  getSelectionSnapshot: m.getSelectionSnapshot,
  getSelectionEntries: vi.fn(),
  asListingLookupError: () => null,
}))
vi.mock('../file-operations/operation-start-gate', () => ({
  announceRowsStillSettling: vi.fn(),
  announceSelectionUnchanged: vi.fn(),
  retireRowsRefusal: vi.fn(),
}))

import type { FileEntry } from '../../types'
import { readOpenWithRows, type OpenWithPane } from './open-with-rows'

const found = [
  { name: 'a', path: '/found/a', isDirectory: false },
  { name: 'b', path: '/found/b', isDirectory: true },
  { name: 'c', path: '/found/c', isDirectory: false },
] as FileEntry[]

function pane(over: Partial<OpenWithPane> = {}): OpenWithPane {
  return {
    getListingId: () => 'listing-1',
    getSelectedIndices: () => [],
    getCursorIndex: () => 3,
    hasParentEntry: () => true,
    getLastSequence: () => 7,
    getIncludeHidden: () => true,
    getSearchResults: () => null,
    getCursorResult: () => undefined,
    isOnOtherRow: () => false,
    ...over,
  }
}

beforeEach(() => {
  vi.clearAllMocks()
  m.getSelectionSnapshot.mockResolvedValue({ paths: ['/dir/x'], fileCount: 1, folderCount: 0 })
})

describe('readOpenWithRows', () => {
  it('reads the selection, and the cursor row with nothing selected', async () => {
    await readOpenWithRows(pane({ getSelectedIndices: () => [2, 5] }))
    expect(m.getSelectionSnapshot).toHaveBeenLastCalledWith('listing-1', true, [1, 4], 7)
    await expect(readOpenWithRows(pane())).resolves.toEqual({
      paths: ['/dir/x'],
      listingId: 'listing-1',
      fileCount: 1,
      folderCount: 0,
    })
    expect(m.getSelectionSnapshot).toHaveBeenLastCalledWith('listing-1', true, [2], 7)
  })

  it('has nothing to open on the `..` row or on a row that’s no file', async () => {
    await expect(readOpenWithRows(pane({ getCursorIndex: () => 0 }))).resolves.toBeNull()
    await expect(readOpenWithRows(pane({ isOnOtherRow: () => true }))).resolves.toBeNull()
    expect(m.getSelectionSnapshot).not.toHaveBeenCalled()
  })

  it('reads search results off the view, with no listing', async () => {
    const results = { getSearchResults: () => found, getCursorResult: () => found[2] }
    await expect(readOpenWithRows(pane({ ...results, getSelectedIndices: () => [1, 0] }))).resolves.toEqual({
      paths: ['/found/a', '/found/b'],
      listingId: null,
      fileCount: 1,
      folderCount: 1,
    })
    await expect(readOpenWithRows(pane(results))).resolves.toMatchObject({ paths: ['/found/c'], listingId: null })
    await expect(readOpenWithRows(pane({ getSearchResults: () => [] }))).resolves.toBeNull()
  })
})
