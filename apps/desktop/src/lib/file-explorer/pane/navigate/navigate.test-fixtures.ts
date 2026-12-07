/**
 * Shared harness for `navigate.*.test.ts`: fakes the store reads/writes with a
 * REAL `TabManager` per pane (so the pinned-fork tab splice + the commit are
 * observable on real tab state), a real volume map, and spies for the FilePane
 * handle, the resolver, persistence, and focus.
 *
 * No tests of its own — scaffolding, imported by `navigate.commit.test.ts`,
 * `navigate.arms.test.ts`, and `navigate.refusals.test.ts`, the same way
 * `drag-drop-controller.test-fixtures.ts` backs its siblings.
 */
import { vi, type Mock } from 'vitest'
import type { NavigateDeps, PersistEvent, LastUsedPathRecord } from './navigate'
import { createTabManager, getActiveTab, type TabManager } from '../../tabs/tab-state-manager.svelte'
import { createInitialTabState } from '../../tabs/tab-operations'
import type { FilePaneAPI } from '../types'
import type { ConnectionState } from '../../types'
import type { DetermineNavigationPathArgs } from '../../navigation/path-navigation'
import type { VolumeInfo } from '../../types'
import { listedOsVolumeHolding } from '../volume/volume-holding'

/** A live volume map the fake deps resolve paths/names against (a Map so misses are `undefined`). */
const VOLUMES = new Map<string, { id: string; name: string; path: string; aliasRoots?: string[] }>([
  ['root', { id: 'root', name: 'Macintosh HD', path: '/' }],
  ['ext', { id: 'ext', name: 'Ext', path: '/Volumes/Ext' }],
  // A share mounted twice: the row reads the shortest root, the second mount is its alias (#1391).
  [
    'smb-testshare',
    { id: 'smb-testshare', name: 'testshare', path: '/Volumes/testshare', aliasRoots: ['/Volumes/testshare-1'] },
  ],
  ['network', { id: 'network', name: 'Network', path: 'smb://' }],
  ['mtp-dev:65537', { id: 'mtp-dev:65537', name: 'Phone', path: 'mtp://dev/65537' }],
  [
    'sftp-nas-local-22-test_user_1',
    { id: 'sftp-nas-local-22-test_user_1', name: 'Testnas', path: 'sftp://test_user_1@testnas.local:22/srv/data' },
  ],
])

/** `VOLUMES` as the volume list publishes them, for the real holding rule (`volume-holding.ts`). */
const LISTED: VolumeInfo[] = [...VOLUMES.values()].map(
  (v) =>
    ({
      ...v,
      category: v.id === 'root' ? 'main_volume' : 'attached_volume',
      fsType: v.id === 'smb-testshare' ? 'smbfs' : 'apfs',
      caseSensitive: false,
      isEjectable: false,
      aliasRoots: v.aliasRoots ?? [],
    }) as VolumeInfo,
)

/** A FilePane stub: every method a no-op, `navigateToPath` returns a resolvable promise we can track. */
function makePaneRefStub(): {
  ref: FilePaneAPI
  navigateToPath: ReturnType<typeof vi.fn>
  navigateToParent: ReturnType<typeof vi.fn>
  setCursorIndex: ReturnType<typeof vi.fn>
  restoreHistoryCursor: ReturnType<typeof vi.fn>
} {
  const navigateToPath = vi.fn().mockResolvedValue(undefined)
  const navigateToParent = vi.fn().mockResolvedValue(true)
  const setCursorIndex = vi.fn().mockResolvedValue(undefined)
  const restoreHistoryCursor = vi.fn()
  const ref = new Proxy(
    { navigateToPath, navigateToParent, setCursorIndex, restoreHistoryCursor },
    {
      get(target, prop) {
        if (prop in target) return (target as Record<string | symbol, unknown>)[prop]
        return () => undefined
      },
    },
  ) as unknown as FilePaneAPI
  return { ref, navigateToPath, navigateToParent, setCursorIndex, restoreHistoryCursor }
}

export interface Harness {
  deps: NavigateDeps
  mgr: (pane: 'left' | 'right') => TabManager
  tab: (pane: 'left' | 'right') => ReturnType<typeof getActiveTab>
  persistEvents: PersistEvent[]
  lastUsedRecords: LastUsedPathRecord[]
  paneState: Record<'left' | 'right', { paneRef?: ReturnType<typeof makePaneRefStub> }>
  determineNavigationPath: Mock<(args: DetermineNavigationPathArgs) => Promise<string>>
  setFocusedPane: ReturnType<typeof vi.fn>
  addToast: ReturnType<typeof vi.fn>
}

/** The store-backed read/write deps over the real per-pane tab managers (live references, no snapshots). */
function makeStoreDeps(
  managers: Record<'left' | 'right', TabManager>,
  paneState: Record<'left' | 'right', { paneRef?: ReturnType<typeof makePaneRefStub> }>,
  tab: (pane: 'left' | 'right') => ReturnType<typeof getActiveTab>,
): Pick<
  NavigateDeps,
  | 'getTabMgr'
  | 'getPaneVolumeId'
  | 'getPanePath'
  | 'getPaneHistory'
  | 'getPaneVolumePath'
  | 'getPaneVolumeName'
  | 'otherPane'
  | 'setPaneVolumeId'
  | 'setPanePath'
  | 'setPaneHistory'
  | 'getPaneRef'
> {
  return {
    getTabMgr: (pane) => managers[pane],
    getPaneVolumeId: (pane) => tab(pane).volumeId,
    getPanePath: (pane) => tab(pane).path,
    getPaneHistory: (pane) => tab(pane).history,
    getPaneVolumePath: (pane) => volumePathFor(tab(pane).volumeId),
    getPaneVolumeName: (pane) => volumeNameFor(tab(pane).volumeId),
    otherPane: (pane) => (pane === 'left' ? 'right' : 'left'),
    setPaneVolumeId: (pane, volumeId) => {
      tab(pane).volumeId = volumeId
    },
    setPanePath: (pane, path) => {
      tab(pane).path = path
    },
    setPaneHistory: (pane, history) => {
      tab(pane).history = history
    },
    getPaneRef: (pane) => paneState[pane].paneRef?.ref,
  }
}

export interface HarnessOpts {
  left?: { path: string; volumeId: string }
  right?: { path: string; volumeId: string }
  suppressRef?: ('left' | 'right')[]
}

/** Builds one pane's tab manager + (optionally suppressed) FilePane stub from the opts. */
function makePaneFixture(spec: { path: string; volumeId: string } | undefined, suppressed: boolean) {
  const mgr = createTabManager(createInitialTabState(spec?.path ?? '/Users/me', spec?.volumeId ?? 'root'))
  const state: { paneRef?: ReturnType<typeof makePaneRefStub> } = suppressed ? {} : { paneRef: makePaneRefStub() }
  return { mgr, state }
}

/** Where each volume lands when nothing is remembered, when that isn't its root. */
const LANDINGS = new Map<string, string>([['sftp-nas', 'sftp://test_user_1@testnas.local:22/srv/data/photos']])

/** Each connected server's session state; a disk has none. */
const CONNECTION_STATES = new Map<string, ConnectionState>([['sftp-nas', 'direct']])

/** Builds a fresh harness: real per-pane tab managers + spied side effects. */
export function makeHarness(opts?: HarnessOpts): Harness {
  const suppress = new Set(opts?.suppressRef ?? [])
  const left = makePaneFixture(opts?.left, suppress.has('left'))
  const right = makePaneFixture(opts?.right, suppress.has('right'))
  const managers: Record<'left' | 'right', TabManager> = { left: left.mgr, right: right.mgr }
  const paneState: Record<'left' | 'right', { paneRef?: ReturnType<typeof makePaneRefStub> }> = {
    left: left.state,
    right: right.state,
  }

  const persistEvents: PersistEvent[] = []
  const lastUsedRecords: LastUsedPathRecord[] = []

  const determineNavigationPath = vi
    .fn<(args: DetermineNavigationPathArgs) => Promise<string>>()
    .mockImplementation((args: DetermineNavigationPathArgs) => Promise.resolve(args.targetPath))
  const setFocusedPane = vi.fn()
  const addToast = vi.fn()

  const tab = (pane: 'left' | 'right') => getActiveTab(managers[pane])

  const deps: NavigateDeps = {
    ...makeStoreDeps(managers, paneState, tab),
    setFocusedPane,
    getVolumePathById: (volumeId) => VOLUMES.get(volumeId)?.path,
    getVolumeHolding: (path) => {
      const held = listedOsVolumeHolding(path, LISTED)
      return held && { volumeId: held.volume.id, path: held.path }
    },
    getVolumeLandingById: (volumeId) => LANDINGS.get(volumeId),
    getVolumeConnectionStateById: (volumeId) => CONNECTION_STATES.get(volumeId),
    determineNavigationPath,
    persist: (event) => {
      persistEvents.push(event)
      if (event.kind === 'last-used-path') lastUsedRecords.push(event.record)
    },
    addToast,
    tokens: new Map(),
    correctionGen: { value: 0 },
    returnPoints: new Map(),
    // As the capability rows say: the search-results snapshot renders without a listing, and
    // the Servers list (`network` at `smb://`) is a real listing like any folder.
    locationHasListing: ({ volumeId }) => volumeId !== 'search-results',
  }

  return {
    deps,
    mgr: (pane) => managers[pane],
    tab,
    persistEvents,
    lastUsedRecords,
    paneState,
    determineNavigationPath,
    setFocusedPane,
    addToast,
  }
}

/** Volume mount path for a pane's current volume (`smb://` for network, `/` for unknown). */
function volumePathFor(volumeId: string): string {
  if (volumeId === 'network') return 'smb://'
  return VOLUMES.get(volumeId)?.path ?? '/'
}

/** Display name for a pane's current volume (`Network` for the virtual volume, else the live name). */
function volumeNameFor(volumeId: string): string | undefined {
  if (volumeId === 'network') return 'Network'
  return VOLUMES.get(volumeId)?.name
}

/** Flush queued microtasks (the cross-volume async IIFE + correction `.then`). */
export async function flush(): Promise<void> {
  await Promise.resolve()
  await Promise.resolve()
}
