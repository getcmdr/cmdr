/** Which rows Enter on a selection reads: the pane's order, a bound, and a search's own rows. */
import { beforeEach, describe, expect, it, vi } from 'vitest'

const m = vi.hoisted(() => ({ getSelectionEntries: vi.fn() }))
vi.mock('#lib/tauri-commands/index.js', () => ({
  getSelectionEntries: m.getSelectionEntries,
  asListingLookupError: () => null,
}))
vi.mock('../file-operations/operation-start-gate', () => ({
  announceRowsStillSettling: vi.fn(),
  retireRowsRefusal: vi.fn(),
}))

import type { FileEntry } from '../../types'
import { readSelectedEntries, type SelectedEntriesPane } from './selected-entries'

const results = ['a', 'b', 'c', 'd'].map((name) => ({ name, path: `/found/${name}` }) as FileEntry)

function pane(selected: number[], found: FileEntry[] | null = null): SelectedEntriesPane {
  return {
    getListingId: () => 'listing-1',
    getSelectedIndices: () => selected,
    getCursorIndex: () => 0,
    hasParentEntry: () => true,
    getLastSequence: () => 7,
    getIncludeHidden: () => true,
    getSearchResults: () => found,
  }
}

beforeEach(() => {
  vi.clearAllMocks()
  m.getSelectionEntries.mockResolvedValue(['entries'])
})

describe('readSelectedEntries', () => {
  it('reads the rows in the pane’s order, however they were picked, past the `..` row', async () => {
    await expect(readSelectedEntries(pane([9, 2, 10]), { limit: 100, quiet: false })).resolves.toEqual(['entries'])
    expect(m.getSelectionEntries).toHaveBeenCalledExactlyOnceWith('listing-1', true, [1, 8, 9], 7)
  })

  it('reads only the first rows of a selection past the limit', async () => {
    await readSelectedEntries(pane([5, 4, 3]), { limit: 2, quiet: false })
    expect(m.getSelectionEntries).toHaveBeenCalledExactlyOnceWith('listing-1', true, [2, 3], 7)
  })

  it('reads a search-results pane’s rows off its view, which has no `..` row, past one just deleted', async () => {
    await expect(readSelectedEntries(pane([9, 3, 1], results), { limit: 100, quiet: false })).resolves.toEqual([
      results[1],
      results[3],
    ])
    expect(m.getSelectionEntries).not.toHaveBeenCalled()
  })

  it('answers nothing with nothing selected', async () => {
    await expect(readSelectedEntries(pane([]), { limit: 100, quiet: false })).resolves.toBeNull()
    await expect(readSelectedEntries(pane([], results), { limit: 100, quiet: false })).resolves.toBeNull()
  })
})
