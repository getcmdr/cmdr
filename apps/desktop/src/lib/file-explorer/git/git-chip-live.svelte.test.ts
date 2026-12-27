/**
 * The chip's data through both halves: the pane's sync (`git-browser-sync.svelte.ts`) over the real
 * store (`git-store.svelte.ts`), with only the backend faked. Each half's own suite fakes the other,
 * so neither can see whether a `git-state-changed` event reaches the pane.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { flushSync } from 'svelte'
import type { RepoInfo } from './git-store.svelte'

type StateChanged = (payload: { repoRoot: string; info: RepoInfo }) => void

const backend = vi.hoisted(() => ({
  getGitRepoInfo: vi.fn(),
  subscribeGitState: vi.fn(),
  unsubscribeGitState: vi.fn(() => Promise.resolve()),
  emit: undefined as StateChanged | undefined,
  /** The sync's first step after every lookup, so a test can wait for one to be taken in. */
  lookupTaken: vi.fn(),
}))

vi.mock('#lib/tauri-commands/index.js', () => ({
  getGitRepoInfo: backend.getGitRepoInfo,
  subscribeGitState: backend.subscribeGitState,
  unsubscribeGitState: backend.unsubscribeGitState,
  onGitStateChanged: (listener: StateChanged) => {
    backend.emit = listener
    return Promise.resolve(() => {})
  },
}))
vi.mock('./git-portal-intro', () => ({ maybeShowGitPortalIntro: backend.lookupTaken }))
vi.mock('#lib/settings/index.js', () => ({
  getSetting: () => true,
  onSpecificSettingChange: () => () => {},
}))

import { createGitBrowserSync, type GitBrowserSync } from './git-browser-sync.svelte'

function repo(over: Partial<RepoInfo> = {}): RepoInfo {
  return {
    repoRoot: '/repo',
    branch: 'main',
    detachedSha: null,
    unborn: false,
    upstream: null,
    ahead: null,
    behind: null,
    isDirty: false,
    ...over,
  }
}

describe('the git chip follows live changes', () => {
  const disposers: (() => void)[] = []

  /** A pane on `path`, and every branch and dirty flag its chip has shown. */
  function openPane(path: string) {
    let currentPath = $state(path)
    const shown: string[] = []
    let sync!: GitBrowserSync
    const dispose = $effect.root(() => {
      sync = createGitBrowserSync({
        getCurrentPath: () => currentPath,
        getVolumeId: () => 'root',
        getHasBackendListing: () => true,
        getCanonicalPath: () => currentPath,
        goToLocation: () => {},
      })
      $effect(() => {
        const info = sync.gitRepoInfo
        shown.push(info ? `${String(info.branch)}${info.isDirty ? '*' : ''}` : '-')
      })
    })
    flushSync()
    disposers.push(() => {
      sync.cleanup()
      dispose()
    })
    return {
      shown,
      goTo: (next: string) => {
        currentPath = next
        flushSync()
      },
    }
  }

  function report(info: RepoInfo): void {
    backend.emit?.({ repoRoot: info.repoRoot, info })
    flushSync()
  }

  beforeEach(() => {
    backend.getGitRepoInfo.mockReset().mockResolvedValue({ data: repo(), timedOut: false })
    backend.subscribeGitState.mockReset().mockResolvedValue(repo())
  })

  afterEach(() => {
    for (const dispose of disposers.splice(0)) dispose()
  })

  it('shows a branch switched outside the app without a folder change', async () => {
    const pane = openPane('/repo')
    await vi.waitFor(() => {
      expect(pane.shown.at(-1)).toBe('main')
    })

    report(repo({ branch: 'feature' }))
    expect(pane.shown.at(-1)).toBe('feature')

    report(repo({ branch: 'feature', isDirty: true }))
    expect(pane.shown.at(-1)).toBe('feature*')
  })

  it('takes a newer answer from a folder change, since the watcher never sees an edited file', async () => {
    const pane = openPane('/repo')
    await vi.waitFor(() => {
      expect(pane.shown.at(-1)).toBe('main')
    })
    report(repo({ branch: 'feature' }))

    backend.getGitRepoInfo.mockResolvedValue({ data: repo({ branch: 'feature', isDirty: true }), timedOut: false })
    pane.goTo('/repo/src')

    await vi.waitFor(() => {
      expect(pane.shown.at(-1)).toBe('feature*')
    })
  })

  it('keeps an event that arrived while a slower folder-change lookup was running', async () => {
    const pane = openPane('/repo')
    await vi.waitFor(() => {
      expect(pane.shown.at(-1)).toBe('main')
    })

    let answer!: (result: { data: RepoInfo; timedOut: boolean }) => void
    backend.getGitRepoInfo.mockReturnValue(
      new Promise((resolve) => {
        answer = resolve
      }),
    )
    pane.goTo('/repo/src')
    report(repo({ branch: 'feature' }))
    backend.lookupTaken.mockClear()
    answer({ data: repo({ branch: 'main' }), timedOut: false })
    await vi.waitFor(() => {
      expect(backend.lookupTaken).toHaveBeenCalled()
    })
    flushSync()

    expect(pane.shown.at(-1)).toBe('feature')
  })

  it('updates both panes on one repo, and the one that stays after the other leaves', async () => {
    const left = openPane('/repo')
    const right = openPane('/repo/src')
    await vi.waitFor(() => {
      expect(left.shown.at(-1)).toBe('main')
      expect(right.shown.at(-1)).toBe('main')
    })

    report(repo({ branch: 'feature' }))
    expect([left.shown.at(-1), right.shown.at(-1)]).toEqual(['feature', 'feature'])

    backend.getGitRepoInfo.mockResolvedValue({ data: null, timedOut: false })
    left.goTo('/elsewhere')
    await vi.waitFor(() => {
      expect(left.shown.at(-1)).toBe('-')
    })
    report(repo({ branch: 'release' }))
    expect([left.shown.at(-1), right.shown.at(-1)]).toEqual(['-', 'release'])
  })
})
