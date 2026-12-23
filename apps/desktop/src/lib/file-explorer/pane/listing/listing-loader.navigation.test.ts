/**
 * `createListingLoader`'s navigation branches: the walk-up fallback, a cancelled
 * load, the parent step, and the look into an unconfirmed `.exe` first. The token-model suite and its notes:
 * `listing-loader.test.ts`.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'

const h = vi.hoisted(() => ({
  listeners: {
    opening: [] as ((p: unknown) => void)[],
    progress: [] as ((p: unknown) => void)[],
    readComplete: [] as ((p: unknown) => void)[],
    complete: [] as ((p: unknown) => void)[],
    error: [] as ((p: unknown) => void)[],
    cancelled: [] as ((p: unknown) => void)[],
  },
  cancelListing: vi.fn(),
  listDirectoryEnd: vi.fn(),
  listDirectoryStart: vi.fn(),
  findFileIndex: vi.fn(),
  pathExistsChecked: vi.fn(),
  probeSfxArchive: vi.fn(),
  archiveWritability: vi.fn(),
  resolvePathVolume: vi.fn(),
  trackEvent: vi.fn(),
  trackLiveListing: vi.fn(),
  untrackLiveListing: vi.fn(),
  resolveValidPath: vi.fn(),
  getSetting: vi.fn(),
}))

function register(bucket: ((p: unknown) => void)[]) {
  return (cb: (p: unknown) => void) => {
    bucket.push(cb)
    return Promise.resolve(vi.fn())
  }
}

vi.mock('#lib/tauri-commands/index.js', () => ({
  onListingOpening: register(h.listeners.opening),
  onListingStalled: register([]),
  onListingProgress: register(h.listeners.progress),
  onListingReadComplete: register(h.listeners.readComplete),
  onListingComplete: register(h.listeners.complete),
  onListingError: register(h.listeners.error),
  onListingCancelled: register(h.listeners.cancelled),
  cancelListing: h.cancelListing,
  listDirectoryEnd: h.listDirectoryEnd,
  listDirectoryStart: h.listDirectoryStart,
  findFileIndex: h.findFileIndex,
  pathExistsChecked: h.pathExistsChecked,
  probeSfxArchive: h.probeSfxArchive,
  archiveWritability: h.archiveWritability,
  resolvePathVolume: h.resolvePathVolume,
  trackEvent: h.trackEvent,
}))
vi.mock('./listing-liveness', () => ({
  trackLiveListing: h.trackLiveListing,
  untrackLiveListing: h.untrackLiveListing,
}))
vi.mock('../../navigation/path-resolution', () => ({ resolveValidPath: h.resolveValidPath }))
vi.mock('#lib/icon-cache.js', () => ({ evictPerPathIconsForDir: vi.fn() }))
vi.mock('../../rename/rename-activation', () => ({ cancelClickToRename: vi.fn() }))
vi.mock('#lib/ui/toast/index.js', () => ({ dismissTransientToastsForPane: vi.fn() }))
vi.mock('#lib/settings/index.js', () => ({ getSetting: h.getSetting }))
vi.mock('#lib/benchmark.js', () => ({ resetEpoch: vi.fn(), logEvent: vi.fn(), logEventValue: vi.fn() }))
vi.mock('#lib/logging/logger.js', () => ({
  getAppLogger: () => ({ debug: vi.fn(), info: vi.fn(), warn: vi.fn(), error: vi.fn() }),
}))

import { makeHarness } from './listing-loader.test-fixtures'
import { NavigationCancelled } from './listing-loader'
import { pathInsideArchive } from '../volume/archive-paths'
import { resetSfxArchivesForTests } from '../volume/confirmed-sfx-archives.svelte'
import {
  archiveWritabilityOf,
  isConfirmedWritableArchive,
  rememberArchiveWritability,
  resetWritableArchivesForTests,
} from '../volume/confirmed-writable-archives.svelte'
import {
  resetArchiveExtensionOverridesForTests,
  setArchiveExtensionOverrides,
} from '../volume/archive-extension-overrides.svelte'

/** The listingId the factory generated for the most recent (Nth) registered listener set. */
function completeCb(n: number) {
  return h.listeners.complete[n]
}

beforeEach(() => {
  vi.clearAllMocks()
  for (const b of Object.values(h.listeners)) b.length = 0
  h.listDirectoryStart.mockImplementation(
    (_v: unknown, _p: unknown, _hid: unknown, _sb: unknown, _so: unknown, listingId: string) =>
      Promise.resolve({ listingId, status: { kind: 'ok' } }),
  )
  h.findFileIndex.mockResolvedValue(0)
  h.pathExistsChecked.mockResolvedValue({ data: true, timedOut: false })
  // Default: the fallback target's owner is unresolvable, so the loader keeps the
  // pane's own volume. Tests that cross a volume boundary override this.
  h.resolvePathVolume.mockResolvedValue({ volume: null, timedOut: false })
  h.resolveValidPath.mockResolvedValue('/valid')
  h.getSetting.mockReturnValue(false) // 'listing.showTags' off → skip the tag sweep
  h.probeSfxArchive.mockResolvedValue('program')
  h.archiveWritability.mockResolvedValue('notAnArchive')
  resetSfxArchivesForTests()
  resetWritableArchivesForTests()
  resetArchiveExtensionOverridesForTests()
})

describe('createListingLoader — navigateToFallback / handleCancelLoading / navigateToParent branches', () => {
  it('navigateToFallback switches to the root volume when the target is outside a non-root volume', () => {
    const { loader, state, spies } = makeHarness({ volumeId: 'smb-host', volumePath: '/Volumes/x' })
    loader.navigateToFallback('~')
    expect(spies.onVolumeChange).toHaveBeenCalledWith({
      volumeId: 'root',
      volumePath: '/',
      targetPath: '~',
      exact: true,
    })
    expect(state.currentPath).toBe('/a') // outside-volume path handed to onVolumeChange, currentPath left as-is
  })

  it('navigateToFallback loads the target in-place when it is inside the volume', async () => {
    const { loader, state, spies } = makeHarness({ volumeId: 'root' })
    h.resolvePathVolume.mockResolvedValueOnce({ volume: { id: 'root', path: '/' }, timedOut: false })
    loader.navigateToFallback('/some/dir')
    await vi.waitFor(() => {
      expect(state.currentPath).toBe('/some/dir')
    })
    expect(spies.onVolumeChange).not.toHaveBeenCalled()
    await vi.waitFor(() => {
      expect(h.listDirectoryStart).toHaveBeenCalled()
    })
  })

  it('navigateToFallback switches to the volume that owns the target when the walk-up crossed a boundary', async () => {
    // The share unmounted under the pane, so the walk-up climbed out of
    // `/Volumes/testshare` into `/Volumes` — which belongs to the ROOT volume.
    // Listing it under the pane's now-dangling volume id fails with
    // "Volume not found", which is what left a pane stuck for hours.
    const { loader, state, spies } = makeHarness({
      volumeId: 'smb-192-168-50-10-445-testshare',
      volumePath: '/',
      currentPath: '/Volumes/testshare/test_photos',
    })
    h.resolvePathVolume.mockResolvedValueOnce({ volume: { id: 'root', path: '/' }, timedOut: false })
    loader.navigateToFallback('/Volumes')
    await vi.waitFor(() => {
      expect(spies.onVolumeChange).toHaveBeenCalledWith({
        volumeId: 'root',
        volumePath: '/',
        targetPath: '/Volumes',
        exact: true,
      })
    })
    // The switch owns the landing, so the loader must not also list `/Volumes`
    // on the dead volume.
    expect(h.listDirectoryStart).not.toHaveBeenCalled()
    expect(state.currentPath).toBe('/Volumes/testshare/test_photos')
  })

  it('navigateToFallback stays put when the target owner cannot be resolved', async () => {
    // An unresolvable owner (dead mount, timeout) must not trigger a volume
    // switch: falling back to the pane's own volume is the honest guess.
    const { loader, state, spies } = makeHarness({ volumeId: 'smb-host', volumePath: '/Volumes/x' })
    h.resolvePathVolume.mockResolvedValueOnce({ volume: null, timedOut: true })
    loader.navigateToFallback('/Volumes/x/sub')
    await vi.waitFor(() => {
      expect(state.currentPath).toBe('/Volumes/x/sub')
    })
    expect(spies.onVolumeChange).not.toHaveBeenCalled()
  })

  it('the deleted-path walk-up switches volumes end to end', async () => {
    const { loader, state, spies } = makeHarness({
      volumeId: 'smb-192-168-50-10-445-testshare',
      volumePath: '/',
      currentPath: '/Volumes/testshare/gone',
    })
    h.pathExistsChecked.mockResolvedValueOnce({ data: false, timedOut: false })
    h.resolveValidPath.mockResolvedValueOnce('/Volumes')
    h.resolvePathVolume.mockResolvedValueOnce({ volume: { id: 'root', path: '/' }, timedOut: false })
    await loader.loadDirectory({ path: '/Volumes/testshare/gone' })
    h.listeners.error[0]({ listingId: state.listingId, message: 'no such dir' })
    await vi.waitFor(() => {
      expect(spies.onVolumeChange).toHaveBeenCalledWith({
        volumeId: 'root',
        volumePath: '/',
        targetPath: '/Volumes',
        exact: true,
      })
    })
  })

  it('handleCancelLoading is a no-op when not loading or without a listing', () => {
    const { loader, spies } = makeHarness({ loading: false, listingId: '' })
    loader.handleCancelLoading()
    expect(h.cancelListing).not.toHaveBeenCalled()
    expect(spies.onCancelLoading).not.toHaveBeenCalled()
  })

  it('handleCancelLoading cancels the active listing and reports the load it stopped, with nothing shown yet', async () => {
    const { loader, state, spies } = makeHarness({ volumeId: 'root' })
    await loader.loadDirectory({ path: '/a/sub', selectName: 'pick.txt' })
    loader.handleCancelLoading()
    expect(h.cancelListing).toHaveBeenCalledWith(state.listingId)
    expect(spies.onCancelLoading).toHaveBeenCalledWith({
      cancelled: { volumeId: 'root', path: '/a/sub', selectName: 'pick.txt' },
      lastShown: null,
    })
  })

  it('handleCancelLoading reports the last landed location, error screen included, never a superseded load', async () => {
    const { loader, state, spies } = makeHarness({ volumeId: 'root' })
    await loader.loadDirectory({ path: '/a' })
    completeCb(0)({ listingId: state.listingId, totalCount: 1, volumeRoot: '/' })
    await vi.waitFor(() => {
      expect(state.loading).toBe(false)
    })
    await loader.loadDirectory({ path: '/a/locked' })
    h.listeners.error[1]({ listingId: state.listingId, message: 'no', error: { reason: { reason: 'notConnected' } } })
    expect(spies.onPathChange).toHaveBeenCalledWith('/a/locked')

    await loader.loadDirectory({ path: '/b' }) // superseded before it lands
    await loader.loadDirectory({ path: '/c' })
    loader.handleCancelLoading()

    expect(spies.onCancelLoading).toHaveBeenCalledWith({
      cancelled: { volumeId: 'root', path: '/c' },
      lastShown: { volumeId: 'root', path: '/a/locked' },
    })
  })

  it('handleCancelLoading rejects an awaiting navigateToPath with NavigationCancelled', async () => {
    const { loader, state } = makeHarness({ loading: false })
    const outcome = loader.navigateToPath({ path: '/a/sub' }).then(
      () => 'landed',
      (e: unknown) => e,
    )
    await vi.waitFor(() => {
      expect(state.listingId).not.toBe('')
    })
    loader.handleCancelLoading()
    expect(await outcome).toBeInstanceOf(NavigationCancelled)
  })

  it('a cancelled navigateToPath that nobody awaits raises no unhandled rejection', async () => {
    // The cancel flow's own return trip fires and forgets, and a second Escape cancels it.
    const unhandled = vi.fn()
    process.on('unhandledRejection', unhandled)
    try {
      const { loader, state } = makeHarness({ loading: false })
      void loader.navigateToPath({ path: '/a' })
      await vi.waitFor(() => {
        expect(state.listingId).not.toBe('')
      })
      loader.handleCancelLoading()
      await new Promise((resolve) => setTimeout(resolve, 0))
      expect(unhandled).not.toHaveBeenCalled()
    } finally {
      process.off('unhandledRejection', unhandled)
    }
  })

  it('a failed navigateToPath that nobody awaits raises no unhandled rejection', async () => {
    // The pane already shows the listing error. An unhandled rejection on top of it logged
    // the raw message under `FE:uncaught`, path and all, bypassing every typed log site.
    const unhandled = vi.fn()
    process.on('unhandledRejection', unhandled)
    try {
      const { loader, state } = makeHarness({ loading: false })
      void loader.navigateToPath({ path: '/srv/data/Private Person/Medical records' })
      await vi.waitFor(() => {
        expect(state.listingId).not.toBe('')
      })
      loader.resetLoadingState('Permission denied: /srv/data/Private Person/Medical records')
      await new Promise((resolve) => setTimeout(resolve, 0))
      expect(unhandled).not.toHaveBeenCalled()
    } finally {
      process.off('unhandledRejection', unhandled)
    }
  })

  it('an awaiting navigateToPath still sees the listing error', async () => {
    const { loader, state } = makeHarness({ loading: false })
    const outcome = loader.navigateToPath({ path: '/a/locked' }).then(
      () => 'landed',
      (e: unknown) => e,
    )
    await vi.waitFor(() => {
      expect(state.listingId).not.toBe('')
    })
    loader.resetLoadingState('Permission denied')
    const error = await outcome
    expect(error).toBeInstanceOf(Error)
    expect((error as Error).message).toBe('Permission denied')
  })

  it('navigateToParent returns false at the volume root (no `..`: `has-parent.ts` read the listing)', async () => {
    const { loader } = makeHarness({ currentPath: '/', volumePath: '/' })
    await expect(loader.navigateToParent()).resolves.toBe(false)
    expect(h.listDirectoryStart).not.toHaveBeenCalled()
  })

  it('navigateToParent returns false when the canonical path is unresolved', async () => {
    const { loader } = makeHarness({ currentPath: '/a/b', canonicalPath: null, hasParent: true })
    await expect(loader.navigateToParent()).resolves.toBe(false)
    expect(h.listDirectoryStart).not.toHaveBeenCalled()
  })

  it('navigateToParent loads the parent and selects the child folder', async () => {
    const { loader, state } = makeHarness({ currentPath: '/a/b', canonicalPath: '/a/b', hasParent: true })
    await expect(loader.navigateToParent()).resolves.toBe(true)
    expect(state.currentPath).toBe('/a')
    expect(h.listDirectoryStart).toHaveBeenCalled()
  })
})

describe("createListingLoader — a Back / Forward landing restores its entry's cursor", () => {
  async function land(over: Parameters<typeof makeHarness>[0], totalCount: number) {
    const harness = makeHarness(over)
    await harness.loader.loadDirectory({ path: '/b' })
    completeCb(0)({ listingId: harness.state.listingId, totalCount, volumeRoot: '/' })
    await vi.waitFor(() => {
      expect(harness.state.loading).toBe(false)
    })
    return harness
  }

  it('lands on the remembered row where it is now, past the `..` row', async () => {
    h.findFileIndex.mockResolvedValue(7)
    const { state } = await land(
      { hasParent: true, historyCursor: { path: '/b', cursor: { index: 3, rowPath: '/b/x.txt' } } },
      20,
    )
    expect(h.findFileIndex).toHaveBeenCalledWith(state.listingId, 'x.txt', false)
    expect(state.cursorIndex).toBe(8)
  })

  it('falls back to the remembered index, clamped, when the row is gone', async () => {
    h.findFileIndex.mockResolvedValue(null)
    const { state } = await land(
      { hasParent: true, historyCursor: { path: '/b', cursor: { index: 30, rowPath: '/b/gone.txt' } } },
      9,
    )
    // Nine entries plus `..`: the last row is 9.
    expect(state.cursorIndex).toBe(9)
  })

  it('uses the index alone when no row was confirmed', async () => {
    const { state } = await land({ historyCursor: { path: '/b', cursor: { index: 4 } } }, 20)
    expect(h.findFileIndex).not.toHaveBeenCalled()
    expect(state.cursorIndex).toBe(4)
  })

  it('ignores a pending restore meant for another path, and drops it', async () => {
    const { state } = await land({ cursorIndex: 6, historyCursor: { path: '/elsewhere', cursor: { index: 4 } } }, 20)
    expect(state.cursorIndex).toBe(0)
    expect(state.historyCursor).toBeNull()
  })

  it('lets an explicit selectName win over the remembered cursor', async () => {
    h.findFileIndex.mockResolvedValue(2)
    const { loader, state } = makeHarness({ historyCursor: { path: '/b', cursor: { index: 9 } } })
    await loader.loadDirectory({ path: '/b', selectName: 'pick.txt' })
    completeCb(0)({ listingId: state.listingId, totalCount: 20, volumeRoot: '/' })
    await vi.waitFor(() => {
      expect(state.loading).toBe(false)
    })
    expect(state.cursorIndex).toBe(2)
  })
})

describe('createListingLoader — a pane path holding a `..`', () => {
  it('lands on the folder the `..` climbed out of, never a start the backend refuses', async () => {
    // The backend refuses a `..` in a pane path (`wire_path::on_volume`), so a stored tab
    // or history entry holding one would otherwise leave a dead pane showing the refusal.
    const { loader, state } = makeHarness({ volumeId: 'root' })
    await loader.loadDirectory({ path: '/a/b/../c' })
    await vi.waitFor(() => {
      expect(h.listDirectoryStart).toHaveBeenCalledTimes(1)
    })
    expect(h.listDirectoryStart.mock.calls[0][1]).toBe('/a/b')
    expect(state.currentPath).toBe('/a/b')
  })
})

describe('createListingLoader — a path inside an `.exe` nobody pressed Enter on', () => {
  it('asks about the `.exe` before listing, so the pane knows it browses a self-extracting archive', async () => {
    // A restored tab: no Enter probe ran this session, so only the listing can learn it.
    h.probeSfxArchive.mockResolvedValue('archive')
    const { loader } = makeHarness({ volumeId: 'root' })
    await loader.loadDirectory({ path: '/x/setup.exe/docs' })
    await vi.waitFor(() => {
      expect(h.listDirectoryStart).toHaveBeenCalledTimes(1)
    })
    expect(h.probeSfxArchive).toHaveBeenCalledTimes(1)
    expect(h.probeSfxArchive.mock.calls[0].slice(0, 2)).toEqual(['root', '/x/setup.exe'])
    expect(h.probeSfxArchive.mock.invocationCallOrder[0]).toBeLessThan(h.listDirectoryStart.mock.invocationCallOrder[0])
    expect(pathInsideArchive('/x/setup.exe/docs')).toBe(true)

    // Confirmed now: the next listing inside it asks nothing.
    await loader.loadDirectory({ path: '/x/setup.exe' })
    await vi.waitFor(() => {
      expect(h.listDirectoryStart).toHaveBeenCalledTimes(2)
    })
    expect(h.probeSfxArchive).toHaveBeenCalledTimes(1)
  })

  it('lists a plain program or a real folder named `.exe` as before, and a plain path asks nothing', async () => {
    const { loader } = makeHarness({ volumeId: 'root' })
    await loader.loadDirectory({ path: '/x/tools.exe/bin' })
    await vi.waitFor(() => {
      expect(h.listDirectoryStart).toHaveBeenCalledTimes(1)
    })
    expect(pathInsideArchive('/x/tools.exe/bin')).toBe(false)

    h.probeSfxArchive.mockClear()
    await loader.loadDirectory({ path: '/x/docs' })
    await vi.waitFor(() => {
      expect(h.listDirectoryStart).toHaveBeenCalledTimes(2)
    })
    expect(h.probeSfxArchive).not.toHaveBeenCalled()
  })
})

describe('createListingLoader — an archive whose extension the person added', () => {
  it('asks the backend how writes go on every load inside it, a refresh included, per volume', async () => {
    setArchiveExtensionOverrides({ addedArchives: ['ktmod'], addedDocuments: [], removed: [] })
    h.archiveWritability.mockResolvedValue('writable')
    const { loader } = makeHarness({ volumeId: 'root' })
    await loader.loadDirectory({ path: '/x/pack.ktmod/docs' })
    await vi.waitFor(() => {
      expect(isConfirmedWritableArchive('root', '/x/pack.ktmod')).toBe(true)
    })
    expect(h.archiveWritability).toHaveBeenCalledWith('root', '/x/pack.ktmod')
    expect(isConfirmedWritableArchive('usb', '/x/pack.ktmod')).toBe(false)

    // The file became a 7z under the same name: the next load (a refresh) hears it.
    h.archiveWritability.mockResolvedValue('readOnly')
    await loader.loadDirectory({ path: '/x/pack.ktmod' })
    await vi.waitFor(() => {
      expect(archiveWritabilityOf('root', '/x/pack.ktmod')).toBe('readOnly')
    })
  })

  it('keeps a read-only answer, a document one, and the last answer over a failed ask; a built-in name asks nothing', async () => {
    setArchiveExtensionOverrides({ addedArchives: ['ktmod'], addedDocuments: ['odt'], removed: [] })
    h.archiveWritability.mockResolvedValue('readOnly')
    const { loader } = makeHarness({ volumeId: 'root' })
    await loader.loadDirectory({ path: '/x/packed.ktmod' })
    await vi.waitFor(() => {
      expect(archiveWritabilityOf('root', '/x/packed.ktmod')).toBe('readOnly')
    })
    expect(isConfirmedWritableArchive('root', '/x/packed.ktmod')).toBe(false)

    h.archiveWritability.mockResolvedValue('writableDocument')
    await loader.loadDirectory({ path: '/x/letter.odt' })
    await vi.waitFor(() => {
      expect(isConfirmedWritableArchive('root', '/x/letter.odt')).toBe(true)
    })

    h.archiveWritability.mockRejectedValue(new Error('no answer'))
    await loader.loadDirectory({ path: '/x/packed.ktmod/a' })
    await vi.waitFor(() => {
      expect(h.archiveWritability).toHaveBeenCalledTimes(3)
    })
    expect(archiveWritabilityOf('root', '/x/packed.ktmod')).toBe('readOnly')

    h.archiveWritability.mockClear()
    await loader.loadDirectory({ path: '/x/bundle.zip/inner' })
    await vi.waitFor(() => {
      expect(h.listDirectoryStart).toHaveBeenCalledTimes(4)
    })
    expect(h.archiveWritability).not.toHaveBeenCalled()
  })

  it('forgets every answer when the lists change', () => {
    setArchiveExtensionOverrides({ addedArchives: ['ktmod'], addedDocuments: [], removed: [] })
    rememberArchiveWritability('root', '/x/pack.ktmod', 'writable')
    setArchiveExtensionOverrides({ addedArchives: [], addedDocuments: ['ktmod'], removed: [] })
    expect(archiveWritabilityOf('root', '/x/pack.ktmod')).toBeUndefined()
  })
})
