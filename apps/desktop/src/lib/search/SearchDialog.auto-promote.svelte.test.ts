/**
 * Quick find's auto-promotion, from the dialog's side.
 *
 * The rule: an armed quick find promotes itself into a pane on the FIRST batch of a
 * LIVE run, and nothing else does. Two ways that goes wrong and neither announces
 * itself — a promotion on the auto-apply debounce closes the dialog under a user who
 * is still typing, and an arm that outlives a run that found nothing closes the NEXT
 * search the user opens by hand.
 *
 * `SearchDialog.handoff.svelte.test.ts` covers the ⌥⏎ path this reuses.
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { mount, unmount, tick } from 'svelte'
import { writable } from 'svelte/store'
import SearchDialog from './SearchDialog.svelte'
import type { SearchResultEntry } from '#lib/ipc/bindings.js'
import {
  applySearchPrefill,
  clearSearchState,
  searchQueryState,
  setPendingIndexVolumeId,
  setQuery,
  setResults,
} from './search-state.svelte'
import { _resetWalkHandoffForTesting } from './walk-handoff.svelte'
import { _resetForTesting as resetSnapshots } from './snapshot-store.svelte'
import { armAutoPromote, takeAutoPromote } from './snapshot-promotion'

const {
  searchFilesMock,
  searchFilesStreamingMock,
  releaseSearchIndexMock,
  cancelSearchMock,
  prepareSearchIndexMock,
  liveListeners,
  testSettings,
} = vi.hoisted(() => ({
  searchFilesMock: vi.fn((_query: { limit?: number | null }) =>
    Promise.resolve({ entries: [] as unknown[], totalCount: 0, targetVolumeId: 'root' }),
  ),
  searchFilesStreamingMock: vi.fn(() => Promise.resolve({ runId: 'ignored', targetVolumeId: 'root' })),
  releaseSearchIndexMock: vi.fn(() => Promise.resolve()),
  cancelSearchMock: vi.fn(() => Promise.resolve(true)),
  prepareSearchIndexMock: vi.fn(() => Promise.resolve({ ready: true, entryCount: 10, loading: false })),
  liveListeners: {
    progress: new Set<(event: unknown) => void>(),
    complete: new Set<(event: unknown) => void>(),
    indexReady: new Set<(volumeId: string, entryCount: number) => void>(),
  },
  testSettings: { autoApply: false },
}))

vi.mock('#lib/tauri-commands/index.js', () => ({
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
  prepareSearchIndex: prepareSearchIndexMock,
  searchFiles: searchFilesMock,
  searchFilesStreaming: searchFilesStreamingMock,
  cancelSearch: cancelSearchMock,
  isSearchRunLive: vi.fn(() => Promise.resolve(true)),
  onSearchProgress: vi.fn((handler: (event: unknown) => void) => {
    liveListeners.progress.add(handler)
    return Promise.resolve(() => liveListeners.progress.delete(handler))
  }),
  onSearchComplete: vi.fn((handler: (event: unknown) => void) => {
    liveListeners.complete.add(handler)
    return Promise.resolve(() => liveListeners.complete.delete(handler))
  }),
  onSearchCancelled: vi.fn(() => Promise.resolve(() => {})),
  onSearchError: vi.fn(() => Promise.resolve(() => {})),
  releaseSearchIndex: releaseSearchIndexMock,
  translateSearchQuery: vi.fn(() => Promise.resolve({ display: {}, query: { tags: [] } })),
  parseSearchScope: vi.fn(() => Promise.resolve({ includePaths: [], excludePatterns: [] })),
  getSystemDirExcludes: vi.fn(() => Promise.resolve([])),
  onSearchIndexReady: vi.fn((handler: (volumeId: string, entryCount: number) => void) => {
    liveListeners.indexReady.add(handler)
    return Promise.resolve(() => liveListeners.indexReady.delete(handler))
  }),
  getRecentSearches: vi.fn(() => Promise.resolve([])),
  addRecentSearch: vi.fn(() => Promise.resolve()),
  removeRecentSearch: vi.fn(() => Promise.resolve()),
  clearRecentSearches: vi.fn(() => Promise.resolve()),
  applyRecentSearchesMaxCount: vi.fn(() => Promise.resolve()),
  showFileContextMenu: vi.fn(() => Promise.resolve()),
  showInFinder: vi.fn(() => Promise.resolve()),
  trackEvent: vi.fn(() => Promise.resolve()),
  enableDriveIndex: vi.fn(() => Promise.resolve({ status: 'ok', data: { status: 'started' } })),
  mediaIndexSearchOcr: vi.fn(() => Promise.resolve([])),
  mediaIndexSearchSemantic: vi.fn(() => Promise.resolve([])),
  mediaIndexVolumeState: vi.fn(() => Promise.resolve({ enabled: false })),
  mediaIndexThumbnailToken: vi.fn(() => Promise.resolve({ type: 'noPicture' })),
  mediaIndexDropThumbnailTokens: vi.fn(() => Promise.resolve()),
}))

vi.mock('../../routes/viewer/media-view', () => ({
  mediaUrl: (token: string) => `cmdr-media://localhost/${token}`,
}))

vi.mock('#lib/settings/index.js', () => ({
  getSetting: vi.fn((key: string) => {
    if (key === 'ai.provider') return 'off'
    if (key === 'search.autoApply') return testSettings.autoApply
    if (key === 'mediaIndex.enabled') return false
    if (key === 'mediaIndex.showInSearch') return false
    if (key === 'indexing.silencedDrives') return '[]'
    return undefined
  }),
  setSetting: vi.fn(),
  onSpecificSettingChange: vi.fn(() => () => {}),
}))

vi.mock('#lib/stores/volume-store.svelte.js', () => ({ getVolumes: vi.fn(() => []) }))
vi.mock('#lib/indexing/index.js', () => ({
  isVolumeScanning: vi.fn(() => false),
  getEntriesScanned: vi.fn(() => 0),
  ROOT_VOLUME_ID: 'root',
}))
vi.mock('#lib/icon-cache.js', () => ({
  iconCacheVersion: writable(0),
  getCachedIcon: vi.fn(() => undefined),
  getCachedCustomFolderIcon: () => undefined,
}))

function entry(name: string): SearchResultEntry {
  return {
    name,
    path: `/w/${name}`,
    parentPath: '/w',
    isDirectory: false,
    size: 1,
    modifiedAt: 1,
    iconId: 'ext:txt',
    shownSize: { logical: null, physical: null, smart: null, onDiskDiffers: false },
  }
}

/** Let the mount round-trips (prepare, history load, listener install) resolve. */
async function settle(): Promise<void> {
  for (let i = 0; i < 3; i++) {
    await tick()
    await new Promise((r) => setTimeout(r, 0))
  }
}

const live: { component: ReturnType<typeof mount>; target: HTMLElement }[] = []

beforeEach(() => {
  clearSearchState()
  resetSnapshots()
  _resetWalkHandoffForTesting()
  releaseSearchIndexMock.mockClear()
  searchFilesStreamingMock.mockReset()
  searchFilesStreamingMock.mockImplementation(() => Promise.resolve({ runId: 'ignored', targetVolumeId: 'root' }))
  cancelSearchMock.mockClear()
  liveListeners.progress.clear()
  liveListeners.complete.clear()
  liveListeners.indexReady.clear()
  testSettings.autoApply = false
  takeAutoPromote()
})

afterEach(() => {
  while (live.length > 0) {
    const held = live.pop()
    if (!held) break
    try {
      void unmount(held.component)
    } catch {
      /* already gone */
    }
    held.target.remove()
  }
})

/** Mounts the dialog and returns its overlay plus a close-and-unmount helper. */
async function mountDialog(
  props: {
    onShowAllInMainWindow?: (snapshotId: string, options: { inPlace: boolean }) => void
    onClose?: () => void
    volumeId?: string
  } = {},
): Promise<{ overlay: Element; closeDialog: () => Promise<void> }> {
  const target = document.createElement('div')
  document.body.appendChild(target)
  const component = mount(SearchDialog, {
    target,
    props: {
      onNavigate: () => {},
      onOpenFolder: () => {},
      onClose: props.onClose ?? (() => {}),
      onShowAllInMainWindow: props.onShowAllInMainWindow,
      ...(props.volumeId && { searchVolume: { volumeId: props.volumeId, mountRoot: '/w', isNetwork: false } }),
      scopePresets: { currentFolder: '/w', currentFolderUnavailableReason: '', volumeRoot: '/' },
    },
  })
  live.push({ component, target })
  await settle()
  const overlay = target.querySelector('.search-overlay')
  if (!overlay) throw new Error('dialog overlay not found')
  return {
    overlay,
    closeDialog: async () => {
      await unmount(component)
      target.remove()
      live.length = 0
      await settle()
    },
  }
}

/**
 * The run id the runner minted for the first (and only) live run of a test.
 *
 * `searchFilesStreaming` is the seam it crosses, so the mock's call record is where the
 * frontend's own id is observable at all.
 */
function startedRunId(): string {
  const call = searchFilesStreamingMock.mock.calls[0] as unknown[] | undefined
  const runId = call?.[1]
  if (typeof runId !== 'string') throw new Error('no live run was started')
  return runId
}

/** Runs a live search that keeps going: one batch of rows, no terminal event. */
async function runWalkingSearch(overlay: Element): Promise<void> {
  setQuery('report')
  overlay.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))
  await settle()
  const runId = startedRunId()
  for (const handler of liveListeners.progress) {
    handler({
      runId,
      phase: 'walking',
      entries: [entry('report.pdf')],
      matchCount: 1,
      dirsFound: 12,
      currentPath: '/w/deep',
      capped: false,
    })
  }
  await settle()
}

/**
 * A run the index answers whole: its rows and its ending arrive inside the start call,
 * before the dialog has seen a single row while following it. A small folder does this.
 */
function answerWholeRunAtStart(): void {
  searchFilesStreamingMock.mockImplementation(((_query: unknown, runId: string) => {
    for (const listener of liveListeners.progress) {
      listener({
        runId,
        phase: 'readingIndex',
        targetVolumeId: 'root',
        entries: [entry('report.pdf')],
        matchCount: 1,
        dirsFound: 0,
        currentPath: null,
        capped: false,
      })
    }
    for (const listener of liveListeners.complete) {
      listener({
        runId,
        matchCount: 1,
        coverage: {
          walk: 'nothingToWalk',
          kind: 'covered',
          permissionDenied: [],
          declined: [],
          stillCovering: [],
          unresolvedScopes: [],
          uncoveredScopes: [],
          capped: false,
          targetVolumeId: 'root',
        },
      })
    }
    return Promise.resolve({ runId, targetVolumeId: 'root' })
  }) as never)
}

describe('quick find auto-promotion', () => {
  it('promotes a run that ended before the dialog saw its rows, and spends the arm', async () => {
    // The regression: the effect wanted a run still being FOLLOWED when the rows landed,
    // so an index-answered run never promoted, and its arm promoted the next search instead.
    answerWholeRunAtStart()
    const promoted: string[] = []
    armAutoPromote()
    const { overlay } = await mountDialog({ onShowAllInMainWindow: (id: string) => promoted.push(id) })

    setQuery('report')
    overlay.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))
    await settle()

    expect(promoted).toHaveLength(1)
    expect(takeAutoPromote()).toBe(false)
  })

  it('runs and promotes when the index finished loading between two dialogs', async () => {
    // The regression: the first quick find after launch closed its dialog while the index was
    // still loading, so nobody heard it finish. The second one took it for still loading,
    // dropped its run, and sat in the dialog with the pattern typed in.
    answerWholeRunAtStart()
    // A volume of its own: readiness outlives a dialog, and earlier tests made `root` ready.
    setPendingIndexVolumeId('late-index')
    // The first quick find's walk went to the pane still running, so the session it left
    // behind says a search is on. That's not this dialog's.
    searchQueryState.setIsSearching(true)
    const promoted: string[] = []
    applySearchPrefill({ query: 'report', mode: 'filename', scope: '', isDirectory: null, autoRun: true })
    armAutoPromote()
    await mountDialog({ onShowAllInMainWindow: (id: string) => promoted.push(id), volumeId: 'late-index' })

    expect(searchFilesStreamingMock).toHaveBeenCalledTimes(1)
    expect(promoted).toHaveLength(1)
  })

  it('keeps its claim when the index finishes loading under a run that already started', async () => {
    // The regression: the ready event started the same search again, and a second run reads as
    // the person changing the question, so the results stayed in the dialog.
    prepareSearchIndexMock.mockResolvedValueOnce({ ready: false, entryCount: 0, loading: true })
    const promoted: string[] = []
    applySearchPrefill({ query: 'report', mode: 'filename', scope: '', isDirectory: null, autoRun: true })
    armAutoPromote()
    await mountDialog({ onShowAllInMainWindow: (id: string) => promoted.push(id), volumeId: 'loading-index' })
    expect(searchFilesStreamingMock).toHaveBeenCalledTimes(1)

    for (const listener of liveListeners.indexReady) listener('loading-index', 10)
    await settle()
    expect(searchFilesStreamingMock).toHaveBeenCalledTimes(1)

    const runId = startedRunId()
    for (const listener of liveListeners.progress) {
      listener({
        runId,
        phase: 'readingIndex',
        entries: [entry('report.pdf')],
        matchCount: 1,
        dirsFound: 0,
        currentPath: null,
        capped: false,
      })
    }
    await settle()
    expect(promoted).toHaveLength(1)
  })

  it('drops the arm when the dialog closes before a run claims it', async () => {
    armAutoPromote()
    const { closeDialog } = await mountDialog()
    await closeDialog()

    expect(takeAutoPromote()).toBe(false)
  })

  it('promotes the first batch of an armed live run into the current tab, and closes', async () => {
    const promoted: { snapshotId: string; inPlace: boolean }[] = []
    let closed = 0
    armAutoPromote()
    const { overlay } = await mountDialog({
      onShowAllInMainWindow: (snapshotId: string, options: { inPlace: boolean }) =>
        promoted.push({ snapshotId, inPlace: options.inPlace }),
      onClose: () => {
        closed++
      },
    })

    await runWalkingSearch(overlay)

    expect(promoted).toHaveLength(1)
    // Quick find's results replace the folder in its own tab; only ⌥⏎ opens a new one.
    expect(promoted[0]?.inPlace).toBe(true)
    expect(closed).toBe(1)
    // The walk the pane is now being fed by must survive the close it just caused.
    expect(cancelSearchMock).not.toHaveBeenCalled()
  })

  it('leaves an unarmed live run in the dialog', async () => {
    const promoted: string[] = []
    const { overlay } = await mountDialog({ onShowAllInMainWindow: (id: string) => promoted.push(id) })

    await runWalkingSearch(overlay)

    expect(promoted).toEqual([])
  })

  it('ignores results that arrive without a live run, so auto-apply keeps the dialog open', async () => {
    const promoted: string[] = []
    armAutoPromote()
    await mountDialog({ onShowAllInMainWindow: (id: string) => promoted.push(id) })

    setResults([entry('report.pdf')])
    await settle()

    expect(promoted).toEqual([])
    expect(takeAutoPromote()).toBe(true)
  })

  it('consumes the arm on the run that claims it, so a later search stays in the dialog', async () => {
    const promoted: string[] = []
    armAutoPromote()
    const { overlay } = await mountDialog({ onShowAllInMainWindow: (id: string) => promoted.push(id) })

    await runWalkingSearch(overlay)

    expect(promoted).toHaveLength(1)
    expect(takeAutoPromote()).toBe(false)
  })
})
