/** Which of a press's rows the dialog's Extract mode gets, and what finding that out costs. */

import { describe, it, expect, vi } from 'vitest'
import { extractableAmong, extractableRows } from './extractable-rows'

const noFolder = () => false

describe('extractableAmong', () => {
  it('answers nothing when no row is an archive', () => {
    expect(extractableAmong(['/test/a.txt', '/test/b.jpg'], noFolder)).toBeUndefined()
  })

  it('lists the archives in the picked order and counts the rest', () => {
    expect(extractableAmong(['/test/b.zip', '/test/notes.txt', '/test/a.7z', '/test/c.jpg'], noFolder)).toEqual({
      archives: [
        { path: '/test/b.zip', name: 'b.zip' },
        { path: '/test/a.7z', name: 'a.7z' },
      ],
      skipped: 2,
    })
  })

  it('passes a folder named like an archive by', () => {
    expect(extractableAmong(['/test/folder.zip', '/test/a.zip'], (position) => position === 0)).toEqual({
      archives: [{ path: '/test/a.zip', name: 'a.zip' }],
      skipped: 1,
    })
    expect(extractableAmong(['/test/folder.zip'], () => true)).toBeUndefined()
  })
})

describe('extractableRows', () => {
  it('asks about no row when nothing is named like an archive', async () => {
    const foldersAmong = vi.fn(() => Promise.resolve([]))
    expect(await extractableRows({ paths: ['/test/a.txt', '/test/dir'], folderCount: 1 }, foldersAmong)).toBeUndefined()
    expect(foldersAmong).not.toHaveBeenCalled()
  })

  it('asks about no row when the pick holds no folder', async () => {
    const foldersAmong = vi.fn(() => Promise.resolve([]))
    const rows = await extractableRows({ paths: ['/test/a.zip', '/test/b.txt'], folderCount: 0 }, foldersAmong)
    expect(rows?.archives).toHaveLength(1)
    expect(foldersAmong).not.toHaveBeenCalled()
  })

  it('asks only about the rows named like an archive, and drops the folders', async () => {
    const foldersAmong = vi.fn(() => Promise.resolve(['/test/folder.zip']))
    const picked = { paths: ['/test/dir', '/test/folder.zip', '/test/a.zip'], folderCount: 2 }
    expect(await extractableRows(picked, foldersAmong)).toEqual({
      archives: [{ path: '/test/a.zip', name: 'a.zip' }],
      skipped: 2,
    })
    expect(foldersAmong).toHaveBeenCalledExactlyOnceWith([1, 2])
  })
})
