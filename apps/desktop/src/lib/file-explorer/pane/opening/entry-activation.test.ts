/**
 * Tests for `entry-activation.ts`: what happens when a pane opens an entry
 * (Enter, ⌘↓, double-click, the Enter-behavior popup's choices). They pin the
 * arms that used to be reachable only through a mounted pane:
 * - a backend `redirectToPath` (git worktree / submodule) browses elsewhere,
 * - the archive / bundle Enter policy: `browse` falls through, `open` launches,
 *   `ask` raises the popup, and the whole policy is skipped once the PANE is
 *   already inside an archive,
 * - an archive file browses in place like a folder,
 * - a file inside an archive routes to the viewer, not the OS default app (what
 *   the default-app open says and refuses is `default-app-open.test.ts`'s),
 * - every search-results row leaves the snapshot volume first, and an
 *   unresolvable path navigates nowhere,
 * - going up remembers the folder we came from so it lands selected,
 * - a later part of a multi-volume RAR opens its set from the first part when
 *   the folder holds it, and otherwise opens as a plain file.
 */
import { describe, it, expect, vi, beforeEach, type Mock } from 'vitest'
import { toCanonical, type CanonicalPath } from '#lib/path/canonical.js'
import type { FileEntry } from '../../types'

const { launcher, inApp, settings, policy, viewer, navigate, toasts } = vi.hoisted<{
  launcher: { open: Mock<(path: string) => Promise<void>>; openOnVolume: Mock }
  inApp: { viewInAppOrOpen: Mock }
  settings: { getSetting: Mock }
  policy: {
    resolveEnterPolicy: Mock
    enterBehaviorFromSettings: Mock
    pathInsideArchive: Mock
    pathCrossesArchiveBoundary: Mock
    rememberSfxArchive: Mock
    workingCopyVolumeOf: Mock
  }
  viewer: { openFileViewer: Mock }
  toasts: { announceOpeningUnnamed: Mock; dismissToast: Mock }
  navigate: { resolveLocationOrToast: Mock }
}>(() => ({
  // `open` sees the path alone, so most assertions stay one-argument; `openOnVolume`
  // is the module's real two-argument seam, for the test that pins the volume.
  launcher: { open: vi.fn(), openOnVolume: vi.fn() },
  inApp: { viewInAppOrOpen: vi.fn() },
  settings: { getSetting: vi.fn() },
  policy: {
    resolveEnterPolicy: vi.fn(),
    enterBehaviorFromSettings: vi.fn(),
    // Two separate spies on purpose: this module asks the WIDE question about the
    // pane's path (is the pane already showing an archive's contents?) and the
    // NARROW one about an entry's path (is there a real file to hand the OS?).
    // One shared spy would let a site read the other's answer and still pass.
    pathInsideArchive: vi.fn(),
    pathCrossesArchiveBoundary: vi.fn(),
    rememberSfxArchive: vi.fn(),
    workingCopyVolumeOf: vi.fn(),
  },
  viewer: { openFileViewer: vi.fn() },
  toasts: { announceOpeningUnnamed: vi.fn(), dismissToast: vi.fn() },
  navigate: { resolveLocationOrToast: vi.fn() },
}))

vi.mock('#lib/settings/index.js', () => ({ getSetting: settings.getSetting }))
vi.mock('./default-app-open', () => ({
  openWithDefaultAppOrExplain: (volumeId: string, entry: FileEntry) => {
    launcher.openOnVolume(volumeId, entry)
    return launcher.open(entry.path)
  },
}))
vi.mock('./view-in-app', () => ({ viewInAppOrOpen: inApp.viewInAppOrOpen }))
vi.mock('./archive-enter-policy', () => ({
  resolveEnterPolicy: policy.resolveEnterPolicy,
  enterBehaviorFromSettings: policy.enterBehaviorFromSettings,
}))
vi.mock('../volume/archive-paths', async (importActual) => ({
  pathInsideArchive: policy.pathInsideArchive,
  pathCrossesArchiveBoundary: policy.pathCrossesArchiveBoundary,
  // The real name rule: which rows are worth asking the backend about.
  isArchiveContinuationName: (await importActual<typeof import('../volume/archive-paths')>()).isArchiveContinuationName,
  // The real name rule for which rows are worth one probe, and a spy for what a hit records.
  mayHoldSfxArchive: (await importActual<typeof import('../volume/archive-paths')>()).mayHoldSfxArchive,
  // The real rule for which names the person added (the overrides store says).
  isUserAddedArchiveName: (await importActual<typeof import('../volume/archive-paths')>()).isUserAddedArchiveName,
}))
vi.mock('../volume/row-capabilities', () => ({ workingCopyVolumeOf: policy.workingCopyVolumeOf }))
vi.mock('../volume/confirmed-sfx-archives.svelte', () => ({ rememberSfxArchive: policy.rememberSfxArchive }))
vi.mock('./opening-toast', () => ({
  announceOpeningUnnamed: toasts.announceOpeningUnnamed,
  OPENING_TOAST_ID: 'opening-file',
}))
vi.mock('#lib/ui/toast/index.js', () => ({ dismissToast: toasts.dismissToast }))
vi.mock('#lib/file-viewer/open-viewer.js', () => ({ openFileViewer: viewer.openFileViewer }))
vi.mock('../../navigation/navigate-and-select', () => ({ resolveLocationOrToast: navigate.resolveLocationOrToast }))

import {
  ADDED_ARCHIVE_ANSWER_MS,
  createEntryActivation,
  PROBE_STALL_TOAST_MS,
  resolveActivation,
  type EntryActivationDeps,
} from './entry-activation'
import type { ArchiveWritability, SfxProbeAnswer } from '#lib/ipc/bindings.js'
import {
  resetArchiveExtensionOverridesForTests,
  setArchiveExtensionOverrides,
} from '../volume/archive-extension-overrides.svelte'
import { archiveWritabilityOf, resetWritableArchivesForTests } from '../volume/confirmed-writable-archives.svelte'

function entryOf(over: Partial<FileEntry> = {}): FileEntry {
  return {
    name: 'a.txt',
    path: '/dir/a.txt',
    isDirectory: false,
    isSymlink: false,
    permissions: 0o644,
    owner: 'user',
    group: 'staff',
    iconId: 'file',
    ...over,
  }
}

const canonical = (path: string): CanonicalPath => toCanonical(path, '/Users/test')

describe('createEntryActivation', () => {
  let deps: EntryActivationDeps
  let calls: {
    setCurrentPath: Mock
    loadDirectory: Mock
    openEnterMenu: Mock
    onGoToLocation: Mock
    findArchiveSetFirstPart: Mock<(name: string) => Promise<FileEntry | null>>
    probeSfxArchive: Mock<(args: { path: string; probeId: string }) => Promise<SfxProbeAnswer>>
    cancelSfxProbe: Mock<(probeId: string) => void>
    archiveWritability: Mock<(args: { path: string }) => Promise<ArchiveWritability>>
    linkTargetIsDir: Mock<(path: string) => Promise<boolean>>
  }
  let paneState: { currentPath: string; isSearchResultsView: boolean }

  beforeEach(() => {
    vi.clearAllMocks()
    launcher.open.mockResolvedValue(undefined)
    policy.pathInsideArchive.mockReturnValue(false)
    policy.workingCopyVolumeOf.mockReturnValue(null)
    policy.pathCrossesArchiveBoundary.mockReturnValue(false)
    policy.resolveEnterPolicy.mockReturnValue(null)
    policy.enterBehaviorFromSettings.mockReturnValue({})
    settings.getSetting.mockReturnValue('')
    paneState = { currentPath: '/dir', isSearchResultsView: false }
    calls = {
      setCurrentPath: vi.fn((p: string) => {
        paneState.currentPath = p
      }),
      loadDirectory: vi.fn().mockResolvedValue(undefined),
      openEnterMenu: vi.fn(),
      onGoToLocation: vi.fn(),
      findArchiveSetFirstPart: vi.fn().mockResolvedValue(null),
      probeSfxArchive: vi.fn().mockResolvedValue('program'),
      cancelSfxProbe: vi.fn(),
      archiveWritability: vi.fn().mockResolvedValue('writable'),
      linkTargetIsDir: vi.fn().mockResolvedValue(false),
    }
    deps = {
      getCurrentPath: () => paneState.currentPath,
      setCurrentPath: calls.setCurrentPath,
      getCanonicalPath: () => canonical(paneState.currentPath),
      getVolumeId: () => 'root',
      getListingId: () => 'listing-1',
      getIsSearchResultsView: () => paneState.isSearchResultsView,
      loadDirectory: calls.loadDirectory,
      openEnterMenu: calls.openEnterMenu,
      onGoToLocation: calls.onGoToLocation,
      findArchiveSetFirstPart: calls.findArchiveSetFirstPart,
      probeSfxArchive: calls.probeSfxArchive,
      cancelSfxProbe: calls.cancelSfxProbe,
      archiveWritability: calls.archiveWritability,
      linkTargetIsDir: calls.linkTargetIsDir,
    }
  })

  describe('a link the listing left unfollowed', () => {
    const link = entryOf({ name: 'to-folder', path: '/dir/to-folder', isSymlink: true })

    it('browses into it when its target turns out to be a folder', async () => {
      calls.linkTargetIsDir.mockResolvedValue(true)
      await createEntryActivation(deps).handleNavigate(link)
      expect(calls.linkTargetIsDir).toHaveBeenCalledWith('/dir/to-folder')
      expect(calls.loadDirectory).toHaveBeenCalledWith(expect.objectContaining({ path: '/dir/to-folder' }))
      expect(launcher.openOnVolume).not.toHaveBeenCalled()
    })

    it('opens it as a file when the target is a file, unknown, or the look fails', async () => {
      calls.linkTargetIsDir.mockResolvedValue(false)
      await createEntryActivation(deps).handleNavigate(link)
      calls.linkTargetIsDir.mockRejectedValue(new Error('x'))
      await createEntryActivation(deps).handleNavigate(link)
      expect(calls.loadDirectory).not.toHaveBeenCalled()
      expect(launcher.openOnVolume).toHaveBeenCalledTimes(2)
    })

    it('never looks at a plain file', async () => {
      await createEntryActivation(deps).handleNavigate(entryOf({ name: 'a.txt', path: '/dir/a.txt' }))
      expect(calls.linkTargetIsDir).not.toHaveBeenCalled()
    })
  })

  describe('a file whose extension the person added', () => {
    const ktmod = entryOf({ name: 'pack.ktmod', path: '/dir/pack.ktmod', isArchive: true })

    beforeEach(() => {
      resetWritableArchivesForTests()
      setArchiveExtensionOverrides({ addedArchives: ['ktmod'], addedDocuments: [], removed: [] })
      return () => {
        vi.useRealTimers()
        resetArchiveExtensionOverridesForTests()
      }
    })

    it('browses it once the backend confirms an archive, and remembers how writes go', async () => {
      calls.archiveWritability.mockResolvedValue('readOnly')
      await createEntryActivation(deps).handleNavigate(ktmod)
      expect(calls.archiveWritability).toHaveBeenCalledWith({ path: '/dir/pack.ktmod' })
      expect(calls.loadDirectory).toHaveBeenCalledWith({ path: '/dir/pack.ktmod', selectName: undefined })
      expect(archiveWritabilityOf('root', '/dir/pack.ktmod')).toBe('readOnly')
      expect(launcher.open).not.toHaveBeenCalled()
    })

    it('opens it as the plain file it is when its bytes are no archive, or can’t be read', async () => {
      calls.archiveWritability.mockResolvedValue('notAnArchive')
      await createEntryActivation(deps).handleNavigate(ktmod)
      expect(launcher.open).toHaveBeenCalledWith('/dir/pack.ktmod')
      expect(calls.loadDirectory).not.toHaveBeenCalled()
    })

    it('browses on an undecided answer, so the listing shows the drive’s own wait', async () => {
      calls.archiveWritability.mockResolvedValue('undecided')
      await createEntryActivation(deps).handleNavigate(ktmod)
      expect(calls.loadDirectory).toHaveBeenCalledTimes(1)
      expect(launcher.open).not.toHaveBeenCalled()
    })

    // #2347: on a server that stopped answering, Enter waited for good with nothing on screen.
    it('browses when no answer comes for two seconds, so the pane says what it waits for', async () => {
      vi.useFakeTimers()
      let answer: (value: ArchiveWritability) => void = () => {}
      calls.archiveWritability.mockReturnValue(new Promise((resolve) => (answer = resolve)))

      const opening = createEntryActivation(deps).handleNavigate(ktmod)
      await vi.advanceTimersByTimeAsync(ADDED_ARCHIVE_ANSWER_MS - 1)
      expect(calls.loadDirectory).not.toHaveBeenCalled()
      await vi.advanceTimersByTimeAsync(1)
      await opening

      expect(calls.loadDirectory).toHaveBeenCalledWith({ path: '/dir/pack.ktmod', selectName: undefined })
      expect(launcher.open).not.toHaveBeenCalled()
      // The late answer still says how writes go.
      answer('writable')
      await vi.advanceTimersByTimeAsync(0)
      expect(archiveWritabilityOf('root', '/dir/pack.ktmod')).toBe('writable')
    })

    it('stays where the pane went while the answer was on its way', async () => {
      for (const answer of ['readOnly', 'notAnArchive'] as const) {
        paneState.currentPath = '/dir'
        calls.archiveWritability.mockImplementation(() => {
          paneState.currentPath = '/elsewhere'
          return Promise.resolve(answer)
        })
        await createEntryActivation(deps).handleNavigate(ktmod)
        expect(calls.loadDirectory).not.toHaveBeenCalled()
        expect(launcher.open).not.toHaveBeenCalled()
      }
    })

    it('asks nothing for a folder named like one, or a built-in name', async () => {
      await createEntryActivation(deps).handleNavigate(
        entryOf({ name: 'mods.ktmod', path: '/dir/mods.ktmod', isDirectory: true }),
      )
      await createEntryActivation(deps).handleNavigate(entryOf({ name: 'a.zip', path: '/dir/a.zip', isArchive: true }))
      expect(calls.archiveWritability).not.toHaveBeenCalled()
      expect(calls.loadDirectory).toHaveBeenCalledTimes(2)
    })
  })

  describe('an `.exe` that may hold a self-extracting RAR', () => {
    const exe = entryOf({ name: 'setup.exe', path: '/dir/setup.exe' })

    it('browses it when the backend confirms an archive, and remembers it', async () => {
      calls.probeSfxArchive.mockResolvedValue('archive')
      await createEntryActivation(deps).handleNavigate(exe)
      const [sent] = calls.probeSfxArchive.mock.calls[0]
      expect(sent.path).toBe('/dir/setup.exe')
      expect(sent.probeId).toMatch(/^sfx-probe-/)
      expect(policy.rememberSfxArchive).toHaveBeenCalledWith('/dir/setup.exe')
      expect(calls.loadDirectory).toHaveBeenCalledWith(expect.objectContaining({ path: '/dir/setup.exe' }))
      expect(launcher.openOnVolume).not.toHaveBeenCalled()
    })

    it('launches a plain `.exe` exactly as before', async () => {
      await createEntryActivation(deps).handleNavigate(exe)
      expect(calls.probeSfxArchive).toHaveBeenCalledTimes(1)
      expect(launcher.open).toHaveBeenCalledWith('/dir/setup.exe')
      expect(calls.loadDirectory).not.toHaveBeenCalled()
      expect(policy.rememberSfxArchive).not.toHaveBeenCalled()
    })

    it('does nothing at all when Esc stops the probe', async () => {
      let answer: (value: SfxProbeAnswer) => void = () => {}
      calls.probeSfxArchive.mockReturnValue(new Promise((resolve) => (answer = resolve)))
      const activation = createEntryActivation(deps)
      const opening = activation.handleNavigate(exe)
      await vi.waitFor(() => {
        expect(activation.isProbing()).toBe(true)
      })
      expect(activation.cancelProbe()).toBe(true)
      expect(calls.cancelSfxProbe).toHaveBeenCalledWith(calls.probeSfxArchive.mock.calls[0][0].probeId)
      // Even an answer that raced the cancel (the file WAS an archive, or a program) is ignored.
      answer('program')
      await opening
      expect(launcher.openOnVolume).not.toHaveBeenCalled()
      expect(calls.loadDirectory).not.toHaveBeenCalled()
      expect(activation.isProbing()).toBe(false)
      expect(activation.cancelProbe()).toBe(false)
    })

    it('does nothing when the backend reports the cancel', async () => {
      calls.probeSfxArchive.mockResolvedValue('cancelled')
      await createEntryActivation(deps).handleNavigate(exe)
      expect(launcher.openOnVolume).not.toHaveBeenCalled()
      expect(calls.loadDirectory).not.toHaveBeenCalled()
    })

    it('shows the opening toast only once the probe stalls, and dismisses it on a browse', async () => {
      vi.useFakeTimers()
      try {
        let answer: (value: SfxProbeAnswer) => void = () => {}
        calls.probeSfxArchive.mockReturnValue(new Promise((resolve) => (answer = resolve)))
        const opening = createEntryActivation(deps).handleNavigate(exe)
        await vi.advanceTimersByTimeAsync(PROBE_STALL_TOAST_MS - 1)
        expect(toasts.announceOpeningUnnamed).not.toHaveBeenCalled()
        await vi.advanceTimersByTimeAsync(2)
        expect(toasts.announceOpeningUnnamed).toHaveBeenCalledWith(exe)
        answer('archive')
        await opening
        expect(toasts.dismissToast).toHaveBeenCalledWith('opening-file')
      } finally {
        vi.useRealTimers()
      }
    })

    it('launches when the probe itself fails', async () => {
      calls.probeSfxArchive.mockRejectedValue(new Error('ipc gone'))
      await createEntryActivation(deps).handleNavigate(exe)
      expect(launcher.open).toHaveBeenCalledWith('/dir/setup.exe')
    })

    it('never probes a file that is not an `.exe`, or Open in app on one', async () => {
      await createEntryActivation(deps).handleNavigate(entryOf())
      await createEntryActivation(deps).openInDefaultApp(exe)
      expect(calls.probeSfxArchive).not.toHaveBeenCalled()
    })

    it('leaves a search-results pane to launch without a probe', async () => {
      paneState.isSearchResultsView = true
      await createEntryActivation(deps).handleNavigate(exe)
      expect(calls.probeSfxArchive).not.toHaveBeenCalled()
    })

    it('Browse inside probes an `.exe` too', async () => {
      calls.probeSfxArchive.mockResolvedValue('archive')
      await createEntryActivation(deps).browseInside(exe)
      expect(calls.loadDirectory).toHaveBeenCalledWith(expect.objectContaining({ path: '/dir/setup.exe' }))
    })
  })

  describe('a later part of a multi-volume RAR', () => {
    const laterPart = entryOf({ name: 'movie.part2.rar', path: '/dir/movie.part2.rar' })
    const firstPart = entryOf({ name: 'movie.part1.rar', path: '/dir/movie.part1.rar', isArchive: true })

    it('opens the set from its first part, under the first part`s own Enter policy', async () => {
      calls.findArchiveSetFirstPart.mockResolvedValue(firstPart)
      policy.resolveEnterPolicy.mockImplementation((entry: FileEntry) => (entry.isArchive ? 'ask' : null))
      await createEntryActivation(deps).handleNavigate(laterPart)
      expect(calls.findArchiveSetFirstPart).toHaveBeenCalledWith('movie.part2.rar')
      expect(calls.openEnterMenu).toHaveBeenCalledWith(firstPart)
      expect(launcher.openOnVolume).not.toHaveBeenCalled()
    })

    it('browses into the first part when its policy says browse', async () => {
      calls.findArchiveSetFirstPart.mockResolvedValue(firstPart)
      await createEntryActivation(deps).handleNavigate(entryOf({ name: 'backup.r00', path: '/dir/backup.r00' }))
      expect(calls.loadDirectory).toHaveBeenCalledWith({ path: '/dir/movie.part1.rar', selectName: undefined })
      expect(launcher.openOnVolume).not.toHaveBeenCalled()
    })

    it('opens the part itself with the default app when its first part isn`t there', async () => {
      await createEntryActivation(deps).handleNavigate(laterPart)
      expect(launcher.open).toHaveBeenCalledWith('/dir/movie.part2.rar')
    })

    it('opens the part itself when the lookup throws (the listing went away)', async () => {
      calls.findArchiveSetFirstPart.mockRejectedValue(new Error('listing gone'))
      await createEntryActivation(deps).handleNavigate(laterPart)
      expect(launcher.open).toHaveBeenCalledWith('/dir/movie.part2.rar')
    })

    it('asks nothing for an ordinary file', async () => {
      await createEntryActivation(deps).handleNavigate(entryOf())
      expect(calls.findArchiveSetFirstPart).not.toHaveBeenCalled()
      expect(launcher.open).toHaveBeenCalledWith('/dir/a.txt')
    })

    it('asks nothing on a search-results pane, whose rows come from many folders', async () => {
      paneState.isSearchResultsView = true
      await createEntryActivation(deps).handleNavigate(laterPart)
      expect(calls.findArchiveSetFirstPart).not.toHaveBeenCalled()
      expect(launcher.open).toHaveBeenCalledWith('/dir/movie.part2.rar')
    })
  })

  describe('the redirect entries the backend marks', () => {
    it('browses to the redirect target', async () => {
      await createEntryActivation(deps).handleNavigate(entryOf({ name: 'worktree', redirectToPath: '/elsewhere' }))
      expect(calls.setCurrentPath).toHaveBeenCalledWith('/elsewhere')
      expect(calls.loadDirectory).toHaveBeenCalledWith({ path: '/elsewhere' })
    })

    it('leaves the snapshot volume first on a search-results pane', async () => {
      paneState.isSearchResultsView = true
      navigate.resolveLocationOrToast.mockResolvedValue({ volumeId: 'root', path: '/elsewhere' })
      await createEntryActivation(deps).handleNavigate(entryOf({ redirectToPath: '/elsewhere' }))
      expect(calls.onGoToLocation).toHaveBeenCalledWith({ volumeId: 'root', path: '/elsewhere' })
      expect(calls.loadDirectory).not.toHaveBeenCalled()
    })
  })

  describe('the archive / bundle Enter policy', () => {
    it('raises the popup for `ask`', async () => {
      policy.resolveEnterPolicy.mockReturnValue('ask')
      const entry = entryOf({ name: 'a.zip', path: '/dir/a.zip', isArchive: true })
      await createEntryActivation(deps).handleNavigate(entry)
      expect(calls.openEnterMenu).toHaveBeenCalledWith(entry)
      expect(calls.loadDirectory).not.toHaveBeenCalled()
      expect(launcher.openOnVolume).not.toHaveBeenCalled()
    })

    it('launches the OS default app for `open`', async () => {
      policy.resolveEnterPolicy.mockReturnValue('open')
      await createEntryActivation(deps).handleNavigate(
        entryOf({ name: 'a.app', path: '/dir/a.app', isDirectory: true }),
      )
      expect(launcher.open).toHaveBeenCalledWith('/dir/a.app')
      expect(calls.loadDirectory).not.toHaveBeenCalled()
    })

    it('falls through to the browse arm for `browse`', async () => {
      policy.resolveEnterPolicy.mockReturnValue('browse')
      await createEntryActivation(deps).handleNavigate(entryOf({ name: 'a.zip', path: '/dir/a.zip', isArchive: true }))
      expect(calls.loadDirectory).toHaveBeenCalledWith({ path: '/dir/a.zip', selectName: undefined })
    })

    it('skips the policy entirely once the PANE is inside an archive', async () => {
      // The pane's path crosses the boundary; its entries are inner items. This
      // gate reads the WIDE predicate, because a pane sitting AT `/dir/a.zip` is
      // already showing the archive's contents.
      policy.pathCrossesArchiveBoundary.mockImplementation((p: string) => p.startsWith('/dir/a.zip'))
      // The entry itself is genuinely inside, so the viewer arm below takes the
      // narrow answer. Both are set here precisely because they differ: the pane
      // path is AT the archive, the entry path is IN it.
      policy.pathInsideArchive.mockImplementation((p: string) => p.startsWith('/dir/a.zip/'))
      paneState.currentPath = '/dir/a.zip'
      await createEntryActivation(deps).handleNavigate(entryOf({ name: 'inner.txt', path: '/dir/a.zip/inner.txt' }))
      expect(policy.resolveEnterPolicy).not.toHaveBeenCalled()
      expect(viewer.openFileViewer).toHaveBeenCalledWith('/dir/a.zip/inner.txt', 'root', {
        stepOrigin: { listingId: 'listing-1', name: 'inner.txt' },
      })
    })

    it('goes to the real volume instead of showing the popup on a search-results pane', async () => {
      policy.resolveEnterPolicy.mockReturnValue('ask')
      paneState.isSearchResultsView = true
      navigate.resolveLocationOrToast.mockResolvedValue({ volumeId: 'ext', path: '/dir/a.zip' })
      await createEntryActivation(deps).handleNavigate(entryOf({ name: 'a.zip', path: '/dir/a.zip', isArchive: true }))
      expect(calls.openEnterMenu).not.toHaveBeenCalled()
      expect(calls.onGoToLocation).toHaveBeenCalledWith({ volumeId: 'ext', path: '/dir/a.zip' })
    })
  })

  describe('the ordinary arms', () => {
    it('browses into a directory', async () => {
      await createEntryActivation(deps).handleNavigate(entryOf({ name: 'sub', path: '/dir/sub', isDirectory: true }))
      expect(calls.setCurrentPath).toHaveBeenCalledWith('/dir/sub')
      expect(calls.loadDirectory).toHaveBeenCalledWith({ path: '/dir/sub', selectName: undefined })
    })

    it('browses into an archive file in place', async () => {
      await createEntryActivation(deps).handleNavigate(entryOf({ name: 'a.zip', path: '/dir/a.zip', isArchive: true }))
      expect(calls.loadDirectory).toHaveBeenCalledWith({ path: '/dir/a.zip', selectName: undefined })
    })

    it('remembers the folder we came from when going up', async () => {
      paneState.currentPath = '/dir/sub'
      await createEntryActivation(deps).handleNavigate(entryOf({ name: '..', path: '/dir', isDirectory: true }))
      expect(calls.loadDirectory).toHaveBeenCalledWith({ path: '/dir', selectName: 'sub' })
    })

    it('stays put when the `..` row has no path to go to', async () => {
      // `FilePane` falls the row back to the empty path while the pane's own path
      // doesn't canonicalize, and the empty path means "this volume's root" to the
      // backend — so navigating it would leap past every level in between.
      paneState.currentPath = '/dir/sub'
      await createEntryActivation(deps).handleNavigate(entryOf({ name: '..', path: '', isDirectory: true }))
      expect(calls.loadDirectory).not.toHaveBeenCalled()
      expect(calls.setCurrentPath).not.toHaveBeenCalled()
    })

    it('routes a file inside an archive to the viewer with the pane drive volume', async () => {
      policy.pathInsideArchive.mockImplementation((p: string) => p.startsWith('/dir/a.zip/'))
      await createEntryActivation(deps).handleNavigate(entryOf({ name: 'inner.txt', path: '/dir/a.zip/inner.txt' }))
      expect(viewer.openFileViewer).toHaveBeenCalledWith('/dir/a.zip/inner.txt', 'root', {
        stepOrigin: { listingId: 'listing-1', name: 'inner.txt' },
      })
      expect(launcher.openOnVolume).not.toHaveBeenCalled()
    })

    it('hands a file inside a zip Cmdr can write to its app, an `.exe` there without a probe', async () => {
      policy.pathInsideArchive.mockImplementation((p: string) => p.startsWith('/dir/a.zip/'))
      policy.workingCopyVolumeOf.mockReturnValue('root')
      for (const name of ['inner.txt', 'setup.exe']) {
        const entry = entryOf({ name, path: `/dir/a.zip/${name}` })
        await createEntryActivation(deps).handleNavigate(entry)
        expect(launcher.openOnVolume).toHaveBeenLastCalledWith('root', entry)
      }
      expect(policy.workingCopyVolumeOf).toHaveBeenCalledWith('root', '/dir/a.zip/inner.txt')
      expect(viewer.openFileViewer).not.toHaveBeenCalled()
      expect(calls.probeSfxArchive).not.toHaveBeenCalled()
    })

    it('hands a plain file to the OS default app', async () => {
      await createEntryActivation(deps).handleNavigate(entryOf())
      expect(launcher.open).toHaveBeenCalledWith('/dir/a.txt')
    })

    it('asks about the file on the pane’s own drive, which decides whether another app can open it', async () => {
      const entry = entryOf()
      await createEntryActivation(deps).handleNavigate(entry)
      expect(launcher.openOnVolume).toHaveBeenCalledExactlyOnceWith('root', entry)
    })

    it('launches nothing when the entry browses instead', async () => {
      await createEntryActivation(deps).handleNavigate(entryOf({ name: 'sub', path: '/dir/sub', isDirectory: true }))
      expect(launcher.openOnVolume).not.toHaveBeenCalled()
    })

    it('navigates nowhere when a search-results row cannot be resolved', async () => {
      paneState.isSearchResultsView = true
      navigate.resolveLocationOrToast.mockResolvedValue(null)
      await createEntryActivation(deps).handleNavigate(entryOf({ name: 'sub', path: '/gone/sub', isDirectory: true }))
      expect(calls.onGoToLocation).not.toHaveBeenCalled()
      expect(calls.loadDirectory).not.toHaveBeenCalled()
    })
  })

  describe('the popup choices', () => {
    it('browse steps into the entry', async () => {
      await createEntryActivation(deps).browseIntoEntry(entryOf({ name: 'a.zip', path: '/dir/a.zip', isArchive: true }))
      expect(calls.loadDirectory).toHaveBeenCalledWith({ path: '/dir/a.zip', selectName: undefined })
    })

    it('open hands the entry to LaunchServices', async () => {
      await createEntryActivation(deps).openEntryExternally(entryOf({ name: 'a.zip', path: '/dir/a.zip' }))
      expect(launcher.open).toHaveBeenCalledWith('/dir/a.zip')
    })
  })

  describe('Browse inside (⌘↓), whatever the Enter setting says', () => {
    it('steps into an archive set to Open, never launching it', async () => {
      policy.resolveEnterPolicy.mockReturnValue('open')
      await createEntryActivation(deps).browseInside(entryOf({ name: 'a.cbz', path: '/dir/a.cbz', isArchive: true }))
      expect(calls.loadDirectory).toHaveBeenCalledWith({ path: '/dir/a.cbz', selectName: undefined })
      expect(launcher.openOnVolume).not.toHaveBeenCalled()
      expect(calls.openEnterMenu).not.toHaveBeenCalled()
    })

    it('steps into a bundle set to Ask, with no popup', async () => {
      policy.resolveEnterPolicy.mockReturnValue('ask')
      await createEntryActivation(deps).browseInside(entryOf({ name: 'X.app', path: '/dir/X.app', isDirectory: true }))
      expect(calls.loadDirectory).toHaveBeenCalledWith({ path: '/dir/X.app', selectName: undefined })
      expect(calls.openEnterMenu).not.toHaveBeenCalled()
    })

    it('browses into a plain folder, and up through `..`', async () => {
      paneState.currentPath = '/dir/sub'
      await createEntryActivation(deps).browseInside(entryOf({ name: '..', path: '/dir', isDirectory: true }))
      expect(calls.loadDirectory).toHaveBeenCalledWith({ path: '/dir', selectName: 'sub' })
    })

    it('follows a redirect entry to its target', async () => {
      await createEntryActivation(deps).browseInside(entryOf({ name: 'worktree', redirectToPath: '/elsewhere' }))
      expect(calls.loadDirectory).toHaveBeenCalledWith({ path: '/elsewhere' })
    })

    it('leaves the snapshot volume first on a search-results pane', async () => {
      paneState.isSearchResultsView = true
      navigate.resolveLocationOrToast.mockResolvedValue({ volumeId: 'ext', path: '/dir/a.zip' })
      await createEntryActivation(deps).browseInside(entryOf({ name: 'a.zip', path: '/dir/a.zip', isArchive: true }))
      expect(calls.onGoToLocation).toHaveBeenCalledWith({ volumeId: 'ext', path: '/dir/a.zip' })
    })

    it('browses into a later RAR part`s first part when the folder holds it', async () => {
      const firstPart = entryOf({ name: 'movie.part1.rar', path: '/dir/movie.part1.rar', isArchive: true })
      calls.findArchiveSetFirstPart.mockResolvedValue(firstPart)
      policy.resolveEnterPolicy.mockReturnValue('ask')
      await createEntryActivation(deps).browseInside(entryOf({ name: 'movie.part2.rar', path: '/dir/movie.part2.rar' }))
      expect(calls.loadDirectory).toHaveBeenCalledWith({ path: '/dir/movie.part1.rar', selectName: undefined })
      expect(calls.openEnterMenu).not.toHaveBeenCalled()
    })

    it('hands a plain file to whoever stands in for Enter, and never what it steps into', async () => {
      const openPlainFile = vi.fn().mockResolvedValue(undefined)
      const { browseInside } = createEntryActivation(deps)
      const file = entryOf()
      await browseInside(file, openPlainFile)
      expect(openPlainFile).toHaveBeenCalledExactlyOnceWith(file)
      await browseInside(entryOf({ name: 'a.zip', path: '/dir/a.zip', isArchive: true }), openPlainFile)
      await browseInside(entryOf({ name: 'sub', path: '/dir/sub', isDirectory: true }), openPlainFile)
      expect(openPlainFile).toHaveBeenCalledOnce()
      expect(calls.loadDirectory).toHaveBeenCalledTimes(2)
    })

    it('opens anything it can`t step into the way Enter does', async () => {
      await createEntryActivation(deps).browseInside(entryOf())
      expect(launcher.open).toHaveBeenCalledWith('/dir/a.txt')
    })
  })

  describe('Open in app (⇧⏎), whatever the Enter setting says', () => {
    it('launches an archive set to Browse', async () => {
      policy.resolveEnterPolicy.mockReturnValue('browse')
      await createEntryActivation(deps).openInDefaultApp(
        entryOf({ name: 'a.zip', path: '/dir/a.zip', isArchive: true }),
      )
      expect(launcher.open).toHaveBeenCalledWith('/dir/a.zip')
      expect(calls.loadDirectory).not.toHaveBeenCalled()
    })

    it('launches a folder too (the file manager shows it)', async () => {
      await createEntryActivation(deps).openInDefaultApp(entryOf({ name: 'sub', path: '/dir/sub', isDirectory: true }))
      expect(launcher.open).toHaveBeenCalledWith('/dir/sub')
    })

    it('does nothing on the `..` row', async () => {
      await createEntryActivation(deps).openInDefaultApp(entryOf({ name: '..', path: '/', isDirectory: true }))
      expect(launcher.openOnVolume).not.toHaveBeenCalled()
      expect(calls.loadDirectory).not.toHaveBeenCalled()
    })
  })

  describe('View in app (⌥F3)', () => {
    it('hands the row over with its volume and the listing it’s in', async () => {
      const entry = entryOf()
      await createEntryActivation(deps).viewInApp(entry)
      expect(inApp.viewInAppOrOpen).toHaveBeenCalledExactlyOnceWith({ volumeId: 'root', listingId: 'listing-1' }, entry)
    })

    // The pane still holds the listing of the folder it showed before the results.
    it('names no listing for a search result, which is in none', async () => {
      paneState.isSearchResultsView = true
      const entry = entryOf()
      await createEntryActivation(deps).viewInApp(entry)
      expect(inApp.viewInAppOrOpen).toHaveBeenCalledExactlyOnceWith({ volumeId: 'root', listingId: null }, entry)
    })

    it('does nothing on the `..` row', async () => {
      await createEntryActivation(deps).viewInApp(entryOf({ name: '..', path: '/', isDirectory: true }))
      expect(inApp.viewInAppOrOpen).not.toHaveBeenCalled()
    })
  })
})

describe('whether Enter hands a row to an app, for a selection', () => {
  const launching = (over: Partial<EntryActivationDeps> = {}): ReturnType<typeof createEntryActivation> =>
    createEntryActivation({
      getCurrentPath: () => '/dir',
      setCurrentPath: vi.fn(),
      getCanonicalPath: () => canonical('/dir'),
      getVolumeId: () => 'root',
      getListingId: () => 'listing-1',
      getIsSearchResultsView: () => false,
      loadDirectory: vi.fn(),
      openEnterMenu: vi.fn(),
      onGoToLocation: vi.fn(),
      findArchiveSetFirstPart: () => Promise.resolve(null),
      probeSfxArchive: () => Promise.reject(new Error('a selection never probes')),
      cancelSfxProbe: vi.fn(),
      archiveWritability: () => Promise.reject(new Error('not asked')),
      linkTargetIsDir: () => Promise.resolve(false),
      ...over,
    })

  beforeEach(() => {
    vi.clearAllMocks()
    policy.pathInsideArchive.mockReturnValue(false)
    policy.workingCopyVolumeOf.mockReturnValue(null)
    policy.pathCrossesArchiveBoundary.mockReturnValue(false)
    policy.resolveEnterPolicy.mockReturnValue(null)
    policy.enterBehaviorFromSettings.mockReturnValue({})
  })

  it('is yes for a plain file, and for an `.exe` with no probe', async () => {
    await expect(launching().goesToAnApp(entryOf())).resolves.toBe(true)
    await expect(launching().goesToAnApp(entryOf({ name: 'a.exe', path: '/dir/a.exe' }))).resolves.toBe(true)
  })

  it('is no for a folder, and for a link the listing left unfollowed that leads to one', async () => {
    await expect(launching().goesToAnApp(entryOf({ isDirectory: true }))).resolves.toBe(false)
    const link = entryOf({ isSymlink: true })
    await expect(launching().goesToAnApp(link)).resolves.toBe(true)
    await expect(launching({ linkTargetIsDir: () => Promise.resolve(true) }).goesToAnApp(link)).resolves.toBe(false)
  })

  it('is no for a later RAR part whose set Enter would step into', async () => {
    const part = entryOf({ name: 'a.part2.rar', path: '/dir/a.part2.rar' })
    await expect(launching().goesToAnApp(part)).resolves.toBe(true)
    const withFirstPart = launching({
      findArchiveSetFirstPart: () => Promise.resolve(entryOf({ name: 'a.part1.rar' })),
    })
    await expect(withFirstPart.goesToAnApp(part)).resolves.toBe(false)
  })
})

describe('what a tool has to ask about', () => {
  const file = entryOf({ name: 'run.command', path: '/dir/run.command' })
  const folder = entryOf({ name: 'Photos', path: '/dir/Photos', isDirectory: true })
  const bundle = entryOf({ name: 'Thing.app', path: '/dir/Thing.app', isDirectory: true })

  function context(isSearchResultsView = false) {
    return { panePath: '/dir', volumeId: 'root', isSearchResultsView, behavior: {} }
  }

  function activate() {
    const deps = {
      getCurrentPath: () => '/dir',
      setCurrentPath: vi.fn(),
      getCanonicalPath: () => null,
      getVolumeId: () => 'root',
      getListingId: () => 'listing-1',
      getIsSearchResultsView: () => false,
      loadDirectory: vi.fn().mockResolvedValue(undefined),
      openEnterMenu: vi.fn(),
      onGoToLocation: vi.fn(),
      findArchiveSetFirstPart: vi.fn().mockResolvedValue(null),
      probeSfxArchive: vi.fn().mockResolvedValue('program'),
      cancelSfxProbe: vi.fn(),
      archiveWritability: vi.fn().mockResolvedValue('writable'),
      linkTargetIsDir: vi.fn().mockResolvedValue(false),
    }
    return { deps, activation: createEntryActivation(deps) }
  }

  beforeEach(() => {
    vi.clearAllMocks()
    launcher.open.mockResolvedValue(undefined)
    policy.pathInsideArchive.mockReturnValue(false)
    policy.workingCopyVolumeOf.mockReturnValue(null)
    policy.pathCrossesArchiveBoundary.mockReturnValue(false)
    policy.resolveEnterPolicy.mockReturnValue(null)
    policy.enterBehaviorFromSettings.mockReturnValue({})
  })

  describe('resolveActivation', () => {
    it('a plain file launches, and a folder browses', () => {
      expect(resolveActivation(file, context())).toBe('launch')
      expect(resolveActivation(folder, context())).toBe('browse')
    })

    it.each([
      ['browse', 'browse'],
      ['open', 'launch'],
      ['ask', 'choose'],
    ])('a bundle under the `%s` policy resolves to `%s`', (action, expected) => {
      policy.resolveEnterPolicy.mockReturnValue(action)
      expect(resolveActivation(bundle, context())).toBe(expected)
    })

    it('a document package set to Browse is still a file, so it launches: the policy alone never means safe', () => {
      policy.resolveEnterPolicy.mockReturnValue('browse')
      expect(resolveActivation(entryOf({ name: 'a.docx' }), context())).toBe('launch')
    })

    it('a file inside an archive goes to the viewer', () => {
      policy.pathInsideArchive.mockReturnValue(true)
      expect(resolveActivation(file, context())).toBe('viewer')
      // One whose saves can go back in launches, so a tool's open asks a person first.
      policy.workingCopyVolumeOf.mockReturnValue('root')
      expect(resolveActivation(file, context())).toBe('launch')
    })

    it('a redirect browses', () => {
      expect(resolveActivation(entryOf({ redirectToPath: '/elsewhere' }), context())).toBe('browse')
    })

    it('a search result under a policy leaves for its real volume, with no popup', () => {
      policy.resolveEnterPolicy.mockReturnValue('ask')
      expect(resolveActivation(bundle, context(true))).toBe('browse')
    })

    it('a plain file in search results still launches', () => {
      expect(resolveActivation(file, context(true))).toBe('launch')
    })
  })

  describe('openForTool', () => {
    it('browses an unfollowed link to a folder as Enter does, with or without an agreed path', async () => {
      const link = entryOf({ name: 'to-folder', path: '/dir/to-folder', isSymlink: true })
      const { deps, activation } = activate()
      deps.linkTargetIsDir.mockResolvedValue(true)
      expect(await activation.openForTool(link, { mayLaunch: false })).toBe('opened')
      expect(await activation.openForTool(link, { expectedPath: link.path })).toBe('opened')
      expect(await activation.openForTool(link, { expectedPath: '/dir/other' })).toBe('changedWhileAsking')
      expect(deps.loadDirectory).toHaveBeenCalledTimes(2)
      expect(launcher.open).not.toHaveBeenCalled()
    })

    it('a yes on what is still there opens it', async () => {
      const { activation } = activate()
      expect(await activation.openForTool(file, { expectedPath: file.path })).toBe('opened')
      expect(launcher.open).toHaveBeenCalledExactlyOnceWith(file.path)
    })

    it('a yes on something else opens nothing', async () => {
      const { activation } = activate()
      expect(await activation.openForTool(file, { expectedPath: '/dir/other' })).toBe('changedWhileAsking')
      expect(launcher.openOnVolume).not.toHaveBeenCalled()
    })

    it('a yes on an entry set to Ask opens it, with no popup a stray Enter could answer', async () => {
      policy.resolveEnterPolicy.mockReturnValue('ask')
      const { deps, activation } = activate()
      expect(await activation.openForTool(bundle, { expectedPath: bundle.path })).toBe('opened')
      expect(deps.openEnterMenu).not.toHaveBeenCalled()
      expect(launcher.open).toHaveBeenCalledExactlyOnceWith(bundle.path)
    })

    it('with nobody asked, a folder browses', async () => {
      const { deps, activation } = activate()
      expect(await activation.openForTool(folder, { mayLaunch: false })).toBe('opened')
      expect(deps.loadDirectory).toHaveBeenCalled()
    })

    it('for one entry, opens that one and nothing the cursor moved to', async () => {
      const { deps, activation } = activate()
      expect(await activation.openForTool(folder, { mayLaunch: false, onlyPath: '/dir/other' })).toBe(
        'changedWhileAsking',
      )
      expect(await activation.openForTool(folder, { mayLaunch: false, onlyPath: '' })).toBe('changedWhileAsking')
      expect(deps.loadDirectory).not.toHaveBeenCalled()
      expect(await activation.openForTool(folder, { mayLaunch: false, onlyPath: folder.path })).toBe('opened')
      expect(deps.loadDirectory).toHaveBeenCalledOnce()
    })

    it('with nobody asked, a cursor that moved onto a file launches nothing', async () => {
      const { activation } = activate()
      expect(await activation.openForTool(file, { mayLaunch: false })).toBe('changedWhileAsking')
      expect(launcher.openOnVolume).not.toHaveBeenCalled()
    })

    it('with nobody asked, an entry set to Ask raises no popup', async () => {
      policy.resolveEnterPolicy.mockReturnValue('ask')
      const { deps, activation } = activate()
      expect(await activation.openForTool(bundle, { mayLaunch: false })).toBe('changedWhileAsking')
      expect(deps.openEnterMenu).not.toHaveBeenCalled()
    })
  })
})
