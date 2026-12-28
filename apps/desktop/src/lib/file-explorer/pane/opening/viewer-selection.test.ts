/** Which files F3 goes through when several are selected. */
import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { FileEntry } from '../../types'
import type { SelectedEntriesPane } from './selected-entries'

const { readSelectedEntries } = vi.hoisted(() => ({
  readSelectedEntries: vi.fn<() => Promise<FileEntry[] | null>>(),
}))
vi.mock('./selected-entries', () => ({ readSelectedEntries }))

import { readViewerSelection } from './viewer-selection'

const entry = (name: string, isDirectory = false) => ({ name, path: `/photos/${name}`, isDirectory }) as FileEntry

const pane = (selected: number[], results: FileEntry[] | null = null) =>
  ({ getSelectedIndices: () => selected, getSearchResults: () => results }) as SelectedEntriesPane

beforeEach(() => {
  readSelectedEntries.mockReset()
})

describe('readViewerSelection', () => {
  it('is the selected files in the pane’s order, folders left out', async () => {
    readSelectedEntries.mockResolvedValue([entry('raw', true), entry('a.jpg'), entry('b.jpg')])

    await expect(readViewerSelection(pane([0, 1, 2]))).resolves.toEqual({
      kind: 'files',
      files: [entry('a.jpg'), entry('b.jpg')],
    })
  })

  it('is none for one file among folders, which is no trip', async () => {
    readSelectedEntries.mockResolvedValue([entry('raw', true), entry('a.jpg')])

    await expect(readViewerSelection(pane([0, 1]))).resolves.toEqual({ kind: 'none' })
  })

  it('reads nothing for fewer than two rows, or a search-results pane', async () => {
    await expect(readViewerSelection(pane([]))).resolves.toEqual({ kind: 'none' })
    await expect(readViewerSelection(pane([4]))).resolves.toEqual({ kind: 'none' })
    await expect(readViewerSelection(pane([0, 1], [entry('a.jpg'), entry('b.jpg')]))).resolves.toEqual({ kind: 'none' })
    expect(readSelectedEntries).not.toHaveBeenCalled()
  })

  it('says when the rows never settled, so nothing opens on a guess', async () => {
    readSelectedEntries.mockResolvedValue(null)

    await expect(readViewerSelection(pane([0, 1]))).resolves.toEqual({ kind: 'unsettled' })
  })
})
