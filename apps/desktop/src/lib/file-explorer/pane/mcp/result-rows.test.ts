/**
 * An agent naming files on a search-results pane. No listing stands behind those rows, and the one
 * the pane showed before knows other files by other rows, so names resolve among the results alone.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { SearchResultEntry } from '#lib/ipc/bindings.js'
import type { PaneAccess } from '../pane-access'
import type { FilePaneAPI } from '../types'

const ipc = vi.hoisted(() => ({ findFileIndex: vi.fn(), findFileIndices: vi.fn(), getSelectionSnapshot: vi.fn() }))
vi.mock('#lib/tauri-commands/index.js', () => ipc)
vi.mock('#lib/stores/volume-store.svelte.js', () => ({ getVolumes: () => [] }))
vi.mock('#lib/ui/toast/index.js', () => ({ addToast: vi.fn() }))
const results = vi.hoisted(() => ({ entries: [] as SearchResultEntry[] }))
vi.mock('#lib/search/snapshot-store.svelte.js', () => ({
  snapshotIdFromPanePath: (path: string) => (path.startsWith('search-results://') ? path.slice(17) : null),
  getSnapshot: () => ({ entries: results.entries }),
}))

import { createPaneCommands } from '../pane-commands'

const result = (path: string) => ({ name: path.split('/').pop(), path, isDirectory: false }) as SearchResultEntry

function setup(selected: number[] = []) {
  const setSelectedIndices = vi.fn()
  const setCursorIndex = vi.fn(() => Promise.resolve())
  const ref = {
    // A leftover listing must not matter either: it's another folder's.
    getListingId: () => 'listing-of-the-folder-before',
    getCurrentPath: () => 'search-results://sr-1',
    whenLoadSettles: () => Promise.resolve(),
    trailingRowIndexNamed: () => null,
    getRowState: () => ({ unsettledBy: () => ['noListing'] }),
    getSelectedIndices: () => selected,
    releaseSelectionFromOperation: () => null,
    syncStateToMcpNow: () => Promise.resolve(true),
    setSelectedIndices,
    setCursorIndex,
  } as unknown as FilePaneAPI
  const access = { getPaneRef: () => ref } as unknown as PaneAccess
  const commands = createPaneCommands(access, {} as Parameters<typeof createPaneCommands>[1])
  return { ref, commands, setSelectedIndices, setCursorIndex }
}

beforeEach(() => {
  vi.clearAllMocks()
  results.entries = ['/a/plan.txt', '/b/list.txt', '/c/notes.txt', '/d/notes.txt'].map(result)
})

describe('a tool naming files among search results', () => {
  it('selects the results with those names, and asks no listing', async () => {
    const { commands, setSelectedIndices } = setup([0])
    await commands.handleMcpSelectNames('left', ['list.txt'], 'add')
    expect(setSelectedIndices).toHaveBeenCalledExactlyOnceWith([0, 1])
    expect(ipc.findFileIndices).not.toHaveBeenCalled()
  })

  it('moves the cursor to the named result', async () => {
    const { ref, commands, setCursorIndex } = setup()
    await expect(commands.moveCursorByName(ref, 'list.txt')).resolves.toBe(true)
    expect(setCursorIndex).toHaveBeenCalledExactlyOnceWith(1)
    expect(ipc.findFileIndex).not.toHaveBeenCalled()
  })

  it('refuses a name several results share, and touches nothing', async () => {
    const { ref, commands, setSelectedIndices, setCursorIndex } = setup()
    await expect(commands.handleMcpSelectNames('left', ['list.txt', 'notes.txt'], 'replace')).rejects.toMatchObject({
      refusal: 'ambiguousName',
    })
    await expect(commands.moveCursorByName(ref, 'notes.txt')).rejects.toMatchObject({ refusal: 'ambiguousName' })
    expect(setSelectedIndices).not.toHaveBeenCalled()
    expect(setCursorIndex).not.toHaveBeenCalled()
  })

  // `tag` and `multi_rename` read the names off the loaded rows, up to 100: with the second
  // `notes.txt` further down, they acted on the first.
  it('answers every place a name sits, however far down, a cut list with the real count', () => {
    results.entries = [
      ...Array.from({ length: 150 }, (_unused, n) => result(`/a/${String(n)}.txt`)),
      ...['/a/notes.txt', '/z/notes.txt', '/z/notes.txt'].map(result),
      ...Array.from({ length: 4000 }, (_unused, n) => result(`/m/${String(n)}/index.js`)),
    ]
    const { commands } = setup()
    const found = commands.findResultPaths('left', ['notes.txt', '149.txt', 'gone.txt', 'index.js'])
    expect(found?.slice(0, 3)).toEqual([
      { total: 2, paths: ['/a/notes.txt', '/z/notes.txt'] },
      { total: 1, paths: ['/a/149.txt'] },
      { total: 0, paths: [] },
    ])
    expect(found?.[3].total).toBe(4000)
    expect(found?.[3].paths).toHaveLength(20)
  })

  it('has no such answer for a pane that shows a folder', () => {
    const { ref, commands } = setup()
    ref.getCurrentPath = () => '/a'
    expect(commands.findResultPaths('left', ['notes.txt'])).toBeNull()
  })

  it('says which names no result has', async () => {
    const { ref, commands, setSelectedIndices } = setup()
    await expect(commands.handleMcpSelectNames('left', ['gone.txt'], 'replace')).rejects.toThrow(
      'Not found in the left pane: gone.txt',
    )
    await expect(commands.moveCursorByName(ref, 'gone.txt')).resolves.toBe(false)
    expect(setSelectedIndices).not.toHaveBeenCalled()
  })
})
