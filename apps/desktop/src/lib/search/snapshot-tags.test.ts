/**
 * A tag change on a search results pane's rows (#150): the backend names the rows, the disk says
 * what they carry, and only those rows change.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { destroySnapshotTags, initSnapshotTags } from './snapshot-tags'
import {
  _resetForTesting,
  applySnapshotSort,
  getMutationTick,
  getOrCreate,
  getRankedEntries,
  getSnapshot,
} from './snapshot-store.svelte'
import type { RowTags, SearchResultEntry, TagRef } from '#lib/ipc/bindings.js'

const { onTagsMayHaveChanged, readTags, unlisten } = vi.hoisted(() => ({
  onTagsMayHaveChanged: vi.fn(),
  readTags: vi.fn<(volumeId: string, paths: string[]) => Promise<{ data: RowTags[]; timedOut: boolean }>>(),
  unlisten: vi.fn(),
}))

vi.mock('#lib/tauri-commands/index.js', () => ({ onTagsMayHaveChanged, readTags }))

const A = '/found/a.txt'
const B = '/found/b.txt'
const RED: TagRef = { name: 'Red', color: 6 }
const BLUE: TagRef = { name: 'Blue', color: 4 }

/** The handler the module registered, so a test can play the backend. */
let emit: (paths: string[]) => void
/** What each file carries on disk. A path that isn't here can't be read. */
let disk: Map<string, TagRef[]>

function row(path: string, tags: TagRef[] = []): SearchResultEntry {
  return {
    name: path.slice(path.lastIndexOf('/') + 1),
    path,
    parentPath: '/found',
    isDirectory: false,
    size: 1,
    modifiedAt: null,
    iconId: 'file',
    shownSize: { logical: 1, physical: 1, smart: 1, onDiskDiffers: false },
    tags,
  }
}

function store(id: string, entries: SearchResultEntry[], volumeId = 'root'): void {
  getOrCreate(id, {
    id,
    query: 'txt',
    mode: 'filename',
    filters: {},
    scope: '/found',
    volumeId,
    caseSensitive: false,
    excludeSystemDirs: true,
    entries,
    totalCount: entries.length,
    createdAt: 0,
    label: 'txt',
    sort: null,
  })
}

const tagsIn = (id: string) => getSnapshot(id)?.entries.map((entry) => entry.tags)

function answerFromDisk(_volumeId: string, paths: string[]) {
  const data = paths.flatMap((path) => {
    const tags = disk.get(path)
    return tags === undefined ? [] : [{ path, tags }]
  })
  return Promise.resolve({ data, timedOut: false })
}

/** Names `paths` and waits until every read they asked for has landed. */
async function changed(...paths: string[]): Promise<void> {
  emit(paths)
  await settled()
}

/** The stubbed reads answer in microtasks, so one macrotask later all of them have landed. */
function settled(): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, 0))
}

beforeEach(async () => {
  vi.clearAllMocks()
  _resetForTesting()
  disk = new Map([
    [A, []],
    [B, []],
  ])
  readTags.mockImplementation(answerFromDisk)
  onTagsMayHaveChanged.mockImplementation((handler: (paths: string[]) => void) => {
    emit = handler
    return Promise.resolve(unlisten)
  })
  await initSnapshotTags()
})

afterEach(() => {
  destroySnapshotTags()
})

describe('a tag change', () => {
  it('shows on its row, and leaves the other rows the same objects', async () => {
    store('sr-1', [row(A), row(B)])
    const untouched = getSnapshot('sr-1')?.entries[1]
    const tick = getMutationTick()
    disk.set(A, [RED])

    await changed(A)

    expect(tagsIn('sr-1')).toEqual([[RED], []])
    expect(getSnapshot('sr-1')?.entries[1]).toBe(untouched)
    expect(getMutationTick()).toBeGreaterThan(tick)
    expect(readTags).toHaveBeenCalledExactlyOnceWith('root', [A])
  })

  it('shows on every row of a file listed twice, in one snapshot and in another', async () => {
    store('sr-1', [row(A), row(B), row(A)])
    store('sr-2', [row(A)])
    disk.set(A, [RED])

    await changed(A)

    expect(tagsIn('sr-1')).toEqual([[RED], [], [RED]])
    expect(tagsIn('sr-2')).toEqual([[RED]])
    expect(readTags).toHaveBeenCalledExactlyOnceWith('root', [A])
  })

  it('goes away again when it is undone', async () => {
    store('sr-1', [row(A, [BLUE])])
    disk.set(A, [BLUE, RED])
    await changed(A)
    expect(tagsIn('sr-1')).toEqual([[BLUE, RED]])

    disk.set(A, [BLUE])
    await changed(A)

    expect(tagsIn('sr-1')).toEqual([[BLUE]])
  })

  it('keeps a sorted pane in its order, and the ranked order behind it', async () => {
    store('sr-1', [row(A), row(B)])
    applySnapshotSort('sr-1', { column: 'name', order: 'descending', effectiveSortBy: 'name' }, [1, 0])
    disk.set(A, [RED])

    await changed(A)

    expect(getSnapshot('sr-1')?.entries.map(({ path, tags }) => [path, tags])).toEqual([
      [B, []],
      [A, [RED]],
    ])
    expect(getRankedEntries('sr-1')?.map(({ path, tags }) => [path, tags])).toEqual([
      [A, [RED]],
      [B, []],
    ])
  })
})

describe('a write that failed', () => {
  it('shows what each file has on disk: the one before it changed, the refused one did not', async () => {
    store('sr-1', [row(A), row(B, [BLUE])])
    disk.set(A, [RED])
    disk.set(B, [BLUE])

    await changed(A, B)

    expect(tagsIn('sr-1')).toEqual([[RED], [BLUE]])
  })

  it('leaves a row alone when its tags cannot be read', async () => {
    store('sr-1', [row(A, [BLUE])])
    disk.delete(A)
    const tick = getMutationTick()

    await changed(A)

    expect(tagsIn('sr-1')).toEqual([[BLUE]])
    expect(getMutationTick()).toBe(tick)
  })
})

describe('what it reads', () => {
  it('asks nothing for a file no snapshot lists', async () => {
    store('sr-1', [row(A)])

    await changed('/elsewhere/z.txt')

    expect(readTags).not.toHaveBeenCalled()
  })

  it('reads each row on the volume its search covered', async () => {
    store('sr-1', [row(A)], 'smb-share')
    disk.set(A, [RED])

    await changed(A)

    expect(readTags).toHaveBeenCalledExactlyOnceWith('smb-share', [A])
    expect(tagsIn('sr-1')).toEqual([[RED]])
  })

  it('reads a row again when it changed during the read, so the last change wins', async () => {
    store('sr-1', [row(A)])
    let answerFirst: (answer: { data: RowTags[]; timedOut: boolean }) => void = () => {}
    readTags.mockReturnValueOnce(
      new Promise((resolve) => {
        answerFirst = resolve
      }),
    )
    emit([A])
    disk.set(A, [BLUE])
    emit([A])
    expect(readTags).toHaveBeenCalledTimes(1)

    answerFirst({ data: [{ path: A, tags: [RED] }], timedOut: false })
    await settled()

    expect(readTags).toHaveBeenCalledTimes(2)
    expect(tagsIn('sr-1')).toEqual([[BLUE]])
  })

  it('goes on after a read that threw', async () => {
    store('sr-1', [row(A)])
    readTags.mockRejectedValueOnce(new Error('gone'))
    await changed(A)
    disk.set(A, [RED])

    await changed(A)

    expect(tagsIn('sr-1')).toEqual([[RED]])
  })
})

describe('lifecycle', () => {
  it('subscribes once, and drops the listener on teardown', async () => {
    await initSnapshotTags()
    expect(onTagsMayHaveChanged).toHaveBeenCalledTimes(1)

    destroySnapshotTags()
    expect(unlisten).toHaveBeenCalledTimes(1)
  })
})
