/** Which files F3 goes through: the selected ones, with the cursor on one of them. */
import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { FileEntry } from '../../types'
import type { SelectedEntriesPane } from './selected-entries'

const { readSelectedEntries } = vi.hoisted(() => ({
  readSelectedEntries: vi.fn<() => Promise<FileEntry[] | null>>(),
}))
vi.mock('./selected-entries', () => ({ readSelectedEntries }))

import { pickFileToView, readViewerSelection, type ViewerSelection } from './viewer-selection'

const entry = (name: string, isDirectory = false) => ({ name, path: `/photos/${name}`, isDirectory }) as FileEntry

/** A pane with its cursor on the first selected row, unless told otherwise. */
const pane = (selected: number[], { cursor = selected.at(0) ?? 0, results = null as FileEntry[] | null } = {}) =>
  ({
    getSelectedIndices: () => selected,
    getCursorIndex: () => cursor,
    getSearchResults: () => results,
  }) as SelectedEntriesPane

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

  it('reads nothing with the cursor on a row that isn’t selected, however many are', async () => {
    const rows = Array.from({ length: 50_000 }, (_, row) => row + 1)

    await expect(readViewerSelection(pane(rows, { cursor: 0 }))).resolves.toEqual({ kind: 'none' })
    expect(readSelectedEntries).not.toHaveBeenCalled()
  })

  it('reads nothing for fewer than two rows, or a search-results pane', async () => {
    await expect(readViewerSelection(pane([]))).resolves.toEqual({ kind: 'none' })
    await expect(readViewerSelection(pane([4]))).resolves.toEqual({ kind: 'none' })
    const results = [entry('a.jpg'), entry('b.jpg')]
    await expect(readViewerSelection(pane([0, 1], { results }))).resolves.toEqual({ kind: 'none' })
    expect(readSelectedEntries).not.toHaveBeenCalled()
  })

  it('says when the rows never settled, so nothing opens on a guess', async () => {
    readSelectedEntries.mockResolvedValue(null)

    await expect(readViewerSelection(pane([0, 1]))).resolves.toEqual({ kind: 'unsettled' })
  })
})

describe('pickFileToView', () => {
  const pick = (selection: ViewerSelection, atCursor: FileEntry | null) =>
    pickFileToView({
      readViewerSelection: () => Promise.resolve(selection),
      refreshCursorEntry: () => Promise.resolve(atCursor),
    })
  const files = [entry('a.jpg'), entry('c.jpg')]

  it('is the cursor’s file, among the selected ones', async () => {
    await expect(pick({ kind: 'files', files }, entry('c.jpg'))).resolves.toEqual({
      file: entry('c.jpg'),
      among: ['a.jpg', 'c.jpg'],
    })
  })

  it('is the cursor’s file with the whole folder when the cursor left the selection while it was read', async () => {
    await expect(pick({ kind: 'files', files }, entry('b.txt'))).resolves.toEqual({ file: entry('b.txt') })
  })

  it.each([
    ['a selected folder', entry('raw', true)],
    ['the parent row', entry('..', true)],
    ['no row', null],
  ])('is nothing with the cursor on %s, whatever is selected', async (_what, atCursor) => {
    await expect(pick({ kind: 'files', files }, atCursor)).resolves.toBeNull()
  })

  it('takes the selection and the cursor from the same moment, the press', () => {
    const asked: string[] = []
    void pickFileToView({
      readViewerSelection: () => (asked.push('selection'), Promise.resolve({ kind: 'none' })),
      refreshCursorEntry: () => (asked.push('cursor'), Promise.resolve(null)),
    })
    expect(asked).toEqual(['selection', 'cursor'])
  })
})
