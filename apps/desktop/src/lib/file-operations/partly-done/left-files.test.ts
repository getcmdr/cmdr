import { describe, expect, it } from 'vitest'
import type { LoggedNotTransferred } from '#lib/ipc/bindings.js'
import { groupLeftFiles, leftFilesInLog, leftFilesOf, startsShut, visibleRows } from './left-files'
import { FOUR, leftItem, leftList } from './test-left-behind'

const rowsOf = (list = FOUR) => {
  const groups = groupLeftFiles(leftFilesOf(list))
  return visibleRows(groups, startsShut(groups)).map(({ node, depth }) => [
    depth,
    node.kind,
    node.kind === 'reason' ? node.reason : node.kind === 'more' ? node.files : node.label,
  ])
}

describe('groupLeftFiles', () => {
  it('lists by reason, then folder, and gives a folder’s only file its own row', () => {
    expect(rowsOf()).toEqual([
      [0, 'reason', 'permissionDenied'],
      [1, 'folder', 'february'],
      [2, 'file', 'IMG_1.raw'],
      [2, 'file', 'IMG_2.raw'],
      [2, 'file', 'IMG_3.raw'],
      [1, 'file', 'march/IMG_4.raw'],
    ])
  })

  it('leaves out the folder every file is in', () => {
    expect(rowsOf(leftList([leftItem('/a/b/c.txt'), leftItem('/a/b/d.txt', 'inUse')]))).toEqual([
      [0, 'reason', 'permissionDenied'],
      [1, 'file', 'c.txt'],
      [0, 'reason', 'inUse'],
      [1, 'file', 'd.txt'],
    ])
  })

  it('says which folder the only file is in', () => {
    const only = (path: string, topName?: (folder: string) => string | null) =>
      groupLeftFiles(leftFilesOf(leftList([leftItem(path)])), topName)[0].children.map(({ label }) => label)
    expect(only('/card/photos/february/IMG_1.raw')).toEqual(['february/IMG_1.raw'])
    // A phone's top folder is a number by path.
    expect(only('mtp://test-phone/65537/IMG_1.raw', () => 'Test phone')).toEqual(['Test phone/IMG_1.raw'])
    // A server's top folder has no name of its own.
    expect(only('/IMG_1.raw')).toEqual(['/IMG_1.raw'])
  })

  it('takes no sibling for the folder itself', () => {
    expect(rowsOf(leftList([leftItem('/a/bc/1'), leftItem('/a/b/2')])).slice(1)).toEqual([
      [1, 'file', 'bc/1'],
      [1, 'file', 'b/2'],
    ])
  })
})

describe('a job that left thousands behind', () => {
  // As the backend sends it: 500 items, and the count of all.
  const items = Array.from({ length: 500 }, (_, at) => leftItem(`/card/${String(at % 10)}/${String(at)}.raw`))
  const huge = leftList(items, { files: 2_400, reasons: [{ reason: 'permissionDenied', files: 2_400 }] })

  it('starts with its folders shut, and says how many it doesn’t name', () => {
    const rows = rowsOf(huge)
    expect(rows).toHaveLength(12)
    expect(rows[0]).toEqual([0, 'reason', 'permissionDenied'])
    expect(rows.at(-1)).toEqual([1, 'more', 1_900])
  })

  it('shows every reason at once: a long flat one starts shut beside others', () => {
    const flat = Array.from({ length: 300 }, (_, at) => leftItem(`/card/${String(at)}.raw`))
    const rows = rowsOf(leftList([...flat, leftItem('/card/a:b', 'nameRefused')]))
    expect(rows).toEqual([
      [0, 'reason', 'permissionDenied'],
      [0, 'reason', 'nameRefused'],
      [1, 'file', 'a:b'],
    ])
  })
})

describe('leftFilesInLog', () => {
  const item = (path: string, reason: LoggedNotTransferred['items'][number]['reason']) => ({
    path,
    isFolder: false,
    files: 1,
    holdsUncounted: false,
    reason,
    originalStands: false,
  })

  it('counts each reason itself, and every file past the cap somewhere', () => {
    const one = leftFilesInLog({ files: 9, items: [item('/a', 'locked')], notSure: [] })
    expect(one.reasons).toEqual([{ reason: 'locked', files: 9 }])
    const two = leftFilesInLog({ files: 9, items: [item('/a', 'locked'), item('/b', 'inUse')], notSure: [] })
    expect(two.reasons).toEqual([
      { reason: 'locked', files: 1 },
      { reason: 'inUse', files: 1 },
      { reason: 'other', files: 7 },
    ])
  })
})
