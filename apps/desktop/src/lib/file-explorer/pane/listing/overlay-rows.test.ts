import { afterEach, describe, it, expect, vi, beforeEach } from 'vitest'

const ipc = vi.hoisted(() => ({
  findFileIndices: vi.fn(),
  getFileAt: vi.fn(),
  getSelectionSnapshot: vi.fn(),
}))
vi.mock('#lib/tauri-commands/index.js', async () => ({
  asListingLookupError: (
    await vi.importActual<typeof import('#lib/tauri-commands/listing-gone.js')>('#lib/tauri-commands/listing-gone.js')
  ).asListingLookupError,
  ...ipc,
}))
const announceSelectionUnchanged = vi.hoisted(() => vi.fn())
vi.mock('../file-operations/operation-start-gate', () => ({ announceSelectionUnchanged, retireRowsRefusal: vi.fn() }))
vi.mock('#lib/settings/reactive-settings.svelte.js', () => ({ getShowVirtualGitPortal: () => true }))

import { createBusyFolder } from './busy-folder.test-fixtures'
import { applyBesideOverlayRows, findOverlayRowIndices, isOverlayRow, overlayRowCandidates } from './overlay-rows'

const row = (name: string, iconId: string) => ({ name, iconId })

describe('isOverlayRow', () => {
  it("is a restic repo's `Browse snapshots` row in the repo's own folder", () => {
    expect(isOverlayRow(row('Browse snapshots', 'restic:snapshots'), 'local')).toBe(true)
    expect(isOverlayRow(row('Browse snapshots', 'restic:snapshots'), 'smb')).toBe(true)
  })

  it('is a git portal category row in a real `.git` folder', () => {
    expect(isOverlayRow(row('branches', 'git:branch'), 'local')).toBe(true)
  })

  it('is no real folder, whatever its name', () => {
    expect(isOverlayRow(row('Browse snapshots', 'dir'), 'local')).toBe(false)
    expect(isOverlayRow(row('branches', 'dir'), 'local')).toBe(false)
  })

  it('is no row of a pane already inside a view: those rows ARE the content', () => {
    expect(isOverlayRow(row('main', 'git:branch'), 'git-portal')).toBe(false)
    expect(isOverlayRow(row('latest', 'dir'), 'restic')).toBe(false)
  })
})

describe('overlayRowCandidates', () => {
  it('names the restic row anywhere, and the git categories only in a `.git` folder with the portal on', () => {
    expect(overlayRowCandidates('/r', true)).toEqual(['Browse snapshots'])
    expect(overlayRowCandidates('/repo/.git', true)).toEqual([
      'Browse snapshots',
      'branches',
      'tags',
      'commits',
      'stash',
      'worktrees',
      'submodules',
    ])
    expect(overlayRowCandidates('/repo/.git', false)).toEqual(['Browse snapshots'])
  })
})

describe('findOverlayRowIndices', () => {
  beforeEach(() => {
    vi.clearAllMocks()
  })

  const base = { listingId: 'l1', includeHidden: false, panePath: '/r', paneKind: 'local' as const, gitPortalOn: true }

  it('finds the view row and returns its pane index, past `..`', async () => {
    ipc.findFileIndices.mockResolvedValue({ 'Browse snapshots': 0 })
    ipc.getFileAt.mockResolvedValue(row('Browse snapshots', 'restic:snapshots'))

    const found = await findOverlayRowIndices({ ...base, hasParent: true })

    expect([...found]).toEqual([1])
    expect(ipc.getFileAt).toHaveBeenCalledWith('l1', 0, false)
  })

  it('keeps a real folder that merely shares the name', async () => {
    ipc.findFileIndices.mockResolvedValue({ 'Browse snapshots': 3 })
    ipc.getFileAt.mockResolvedValue(row('Browse snapshots', 'dir'))

    expect((await findOverlayRowIndices({ ...base, hasParent: false })).size).toBe(0)
  })

  it('asks nothing in a pane inside a view', async () => {
    const found = await findOverlayRowIndices({ ...base, paneKind: 'restic', hasParent: true })
    expect(found.size).toBe(0)
    expect(ipc.findFileIndices).not.toHaveBeenCalled()
  })

  it('costs one lookup and nothing more in an ordinary folder', async () => {
    ipc.findFileIndices.mockResolvedValue({})
    expect((await findOverlayRowIndices({ ...base, hasParent: true })).size).toBe(0)
    expect(ipc.getFileAt).not.toHaveBeenCalled()
  })
})

/** Select all works by row number, so the rows it leaves out have to be the ones on screen. */
describe('applyBesideOverlayRows', () => {
  const NAMES = ['Browse snapshots', 'config', 'data', 'keys']

  beforeEach(() => {
    vi.useFakeTimers()
    vi.clearAllMocks()
  })
  afterEach(() => {
    vi.useRealTimers()
  })

  function setup(names = NAMES) {
    const folder = createBusyFolder({ names, hasParent: true, paneHears: 'afterRefusal' })
    ipc.findFileIndices.mockImplementation(folder.findFileIndices)
    ipc.getFileAt.mockImplementation((_id: string, index: number) => {
      const name = folder.backendNames()[index]
      return Promise.resolve(row(name, name === 'Browse snapshots' ? 'restic:snapshots' : 'dir'))
    })
    ipc.getSelectionSnapshot.mockImplementation(folder.getSelectionSnapshot)
    const lookup = {
      listingId: folder.pane.getListingId(),
      includeHidden: true,
      panePath: '/r',
      paneKind: 'local' as const,
      hasParent: true,
    }
    return { folder, lookup }
  }

  it('leaves out the view row where it sits now, never the file that took its place', async () => {
    const { folder, lookup } = setup()
    folder.changeDuring([{ insert: 'A new file' }, { insert: 'Another new file' }])
    let left: (string | undefined)[] = []
    const done = applyBesideOverlayRows(folder.rowState, lookup, (skip) => {
      left = [...skip].map((index) => folder.paneNames()[index - 1])
    })
    await vi.advanceTimersByTimeAsync(5000)
    await expect(done).resolves.toBe(true)
    expect(left).toEqual(['Browse snapshots'])
  })

  it('applies nothing and says so when the rows never hold still', async () => {
    const { folder, lookup } = setup()
    folder.changeDuring('endless')
    const apply = vi.fn()
    const done = applyBesideOverlayRows(folder.rowState, lookup, apply)
    await vi.advanceTimersByTimeAsync(5000)
    await expect(done).resolves.toBe(false)
    expect(apply).not.toHaveBeenCalled()
    expect(announceSelectionUnchanged).toHaveBeenCalledOnce()
  })

  it('asks for no second look in a folder with no view row, however busy', async () => {
    const { folder, lookup } = setup(['config', 'data'])
    folder.changeDuring('endless')
    const apply = vi.fn()
    await expect(applyBesideOverlayRows(folder.rowState, lookup, apply)).resolves.toBe(true)
    expect(apply).toHaveBeenCalledExactlyOnceWith(new Set())
    expect(folder.lookups()).toBe(1)
    expect(ipc.getSelectionSnapshot).not.toHaveBeenCalled()
  })

  it('selects nothing in another folder the pane walked to meanwhile, and says nothing about it', async () => {
    const apply = vi.fn()
    // Whichever way the lookup for the folder left behind ends: found, not found, or gone.
    for (const answer of [
      () => Promise.resolve({ 'Browse snapshots': 0 }),
      () => Promise.resolve({}),
      () => Promise.reject(new Error('listing gone')),
    ]) {
      const { folder, lookup } = setup()
      ipc.findFileIndices.mockImplementation(() => {
        folder.leave()
        return answer()
      })
      const done = applyBesideOverlayRows(folder.rowState, lookup, apply)
      await vi.advanceTimersByTimeAsync(5000)
      await expect(done).resolves.toBe(false)
    }
    expect(apply).not.toHaveBeenCalled()
    expect(announceSelectionUnchanged).not.toHaveBeenCalled()
  })

  it.each([
    ['holds a view row', NAMES],
    ['holds none', ['config', 'data']],
  ])('selects nothing once the tool it runs for has given up, in a folder that %s', async (_what, names) => {
    const { folder, lookup } = setup(names)
    ipc.findFileIndices.mockImplementation(async (...args: Parameters<typeof folder.findFileIndices>) => {
      await new Promise((resolve) => setTimeout(resolve, 2000))
      return folder.findFileIndices(...args)
    })
    const apply = vi.fn()
    const done = applyBesideOverlayRows(folder.rowState, lookup, apply, Date.now() + 1000)
    await vi.advanceTimersByTimeAsync(9000)
    await expect(done).resolves.toBe(false)
    expect(apply).not.toHaveBeenCalled()
  })

  it('skips nothing when the lookup throws, rather than failing the select-all', async () => {
    const { folder, lookup } = setup()
    ipc.findFileIndices.mockRejectedValue(new Error('listing gone'))
    const apply = vi.fn()
    await expect(applyBesideOverlayRows(folder.rowState, lookup, apply)).resolves.toBe(true)
    expect(apply).toHaveBeenCalledExactlyOnceWith(new Set())
  })
})
