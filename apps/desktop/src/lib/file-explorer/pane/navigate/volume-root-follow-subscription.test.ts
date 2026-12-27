/**
 * The explorer's subscription to the three events that move a place's paths:
 * `volume-root-changed`, `server-place-moved`, and `server-forgotten`. The follow logic itself is
 * covered beside each rule; here the wiring is: each event reaches its rule with the app's own
 * writers, a rule that throws is logged instead of escaping, and cleanup unsubscribes.
 */

import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { ServerForgotten, ServerPlaceMoved, VolumeRootChanged } from '#lib/ipc/bindings.js'

type Handler<T> = (payload: T) => void

const mocks = vi.hoisted(() => {
  /** The handler each `on*` mock captured, set when the subscription starts. */
  const handlers: { rootHandler: unknown; moveHandler: unknown; forgetHandler: unknown } = {
    rootHandler: undefined,
    moveHandler: undefined,
    forgetHandler: undefined,
  }
  return {
    ...handlers,
    unlisten: vi.fn(),
    getLastUsedPathForVolume: vi.fn(),
    forgetLastUsedPathForVolume: vi.fn(),
    saveLastUsedPathForVolume: vi.fn(),
    applyVolumeRootChanged: vi.fn(),
    applyServerPlaceMoved: vi.fn(),
    dismissSignInForPlaces: vi.fn(),
    followVolumeMove: vi.fn(),
    followVolumeColor: vi.fn(),
    notePlacesMoved: vi.fn(),
    warn: vi.fn(),
  }
})

vi.mock('#lib/tauri-commands/index.js', () => ({
  onVolumeRootChanged: (h: unknown) => {
    mocks.rootHandler = h
    return Promise.resolve(mocks.unlisten)
  },
  onServerPlaceMoved: (h: unknown) => {
    mocks.moveHandler = h
    return Promise.resolve(mocks.unlisten)
  },
  onServerForgotten: (h: unknown) => {
    mocks.forgetHandler = h
    return Promise.resolve(mocks.unlisten)
  },
}))
vi.mock('#lib/app-status-store.js', () => ({
  getLastUsedPathForVolume: mocks.getLastUsedPathForVolume,
  forgetLastUsedPathForVolume: mocks.forgetLastUsedPathForVolume,
  saveLastUsedPathForVolume: mocks.saveLastUsedPathForVolume,
}))
vi.mock('#lib/stores/volume-store.svelte.js', () => ({
  applyVolumeRootChanged: mocks.applyVolumeRootChanged,
  applyServerPlaceMoved: mocks.applyServerPlaceMoved,
}))
vi.mock('#lib/servers/sign-in-sheet-state.svelte.js', () => ({
  dismissSignInForPlaces: mocks.dismissSignInForPlaces,
}))
vi.mock('#lib/media-index/network-volume-prefs.js', () => ({ followVolumeMove: mocks.followVolumeMove }))
vi.mock('../volume/volume-colors', () => ({ followVolumeColor: mocks.followVolumeColor }))
vi.mock('./place-moves.svelte', () => ({ notePlacesMoved: mocks.notePlacesMoved }))
vi.mock('#lib/logging/logger.js', () => ({
  getAppLogger: () => ({ warn: mocks.warn, info: vi.fn(), debug: vi.fn(), error: vi.fn() }),
}))

import { createTabManager } from '../../tabs/tab-state-manager.svelte'
import { createInitialTabState } from '../../tabs/tab-operations'
import { createVolumeRootFollow } from './volume-root-follow'

const NAS = 'sftp-nas-local-22-test_user_1'
const OLD_ROOT = 'sftp://test_user_1@testnas.local:22/srv/data/tmp'
const NEW_ROOT = 'sftp://test_user_1@testnas.local:22/srv/data'

const WIDENED: VolumeRootChanged = {
  volumeId: NAS,
  oldRoot: OLD_ROOT,
  newRoot: NEW_ROOT,
  oldLanding: OLD_ROOT,
  newLanding: NEW_ROOT,
  kind: 'edited',
}

function setup() {
  const managers = {
    left: createTabManager(createInitialTabState(OLD_ROOT, NAS)),
    right: createTabManager(createInitialTabState('/Users/test_user_1', 'root')),
  }
  const navigate = vi.fn(() => ({ status: 'started' as const, settled: Promise.resolve() }))
  const follow = createVolumeRootFollow({
    getTabMgr: (pane) => managers[pane],
    navigate,
    saveTabs: vi.fn(),
  })
  return { follow, navigate }
}

const flush = () => new Promise((resolve) => setTimeout(resolve, 0))

beforeEach(() => {
  vi.clearAllMocks()
  mocks.getLastUsedPathForVolume.mockResolvedValue(undefined)
  mocks.forgetLastUsedPathForVolume.mockResolvedValue(undefined)
  mocks.saveLastUsedPathForVolume.mockResolvedValue(undefined)
})

describe('createVolumeRootFollow', () => {
  it('routes volume-root-changed through the store patch, the pane, and the remembered path', async () => {
    mocks.getLastUsedPathForVolume.mockResolvedValue(OLD_ROOT)
    const { follow, navigate } = setup()
    await follow.init()

    ;(mocks.rootHandler as Handler<VolumeRootChanged>)(WIDENED)
    await flush()

    expect(mocks.applyVolumeRootChanged).toHaveBeenCalledWith(WIDENED)
    expect(navigate).toHaveBeenCalledTimes(1)
    expect(mocks.saveLastUsedPathForVolume).toHaveBeenCalledWith(NAS, NEW_ROOT)
  })

  it('routes server-forgotten to the remembered-path cleanup, for each place and for Servers', async () => {
    mocks.getLastUsedPathForVolume.mockResolvedValue('smb://testnas/share')
    const { follow } = setup()
    await follow.init()

    const forgotten: ServerForgotten = { volumeIds: ['smb-a', 'smb-b'], shareListPaths: ['smb://testnas'] }
    ;(mocks.forgetHandler as Handler<ServerForgotten>)(forgotten)
    await flush()

    expect(mocks.forgetLastUsedPathForVolume).toHaveBeenCalledWith('smb-a')
    expect(mocks.forgetLastUsedPathForVolume).toHaveBeenCalledWith('smb-b')
    expect(mocks.forgetLastUsedPathForVolume).toHaveBeenCalledWith('network')
  })

  it('routes server-place-moved to the move rule without a warning', async () => {
    const { follow } = setup()
    await follow.init()

    const moved = {
      oldPrefix: 'sftp://test_user_1@testnas.local:22',
      newPrefix: 'sftp://test_user_1@testnas2.local:22',
      places: [
        {
          oldVolumeId: 'sftp-old',
          newVolumeId: 'sftp-new',
          newRoot: NEW_ROOT,
          newLanding: NEW_ROOT,
          name: 'Testnas',
          connectionState: null,
        },
      ],
    } satisfies ServerPlaceMoved
    ;(mocks.moveHandler as Handler<ServerPlaceMoved>)(moved)
    await flush()

    expect(mocks.warn).not.toHaveBeenCalled()
    // What's stored by volume id follows the place to its new one: its color, its index choices.
    expect(mocks.followVolumeColor).toHaveBeenCalledWith('sftp-old', 'sftp-new')
    expect(mocks.followVolumeMove).toHaveBeenCalledWith('sftp-old', 'sftp-new')
  })

  it('logs a rule that throws instead of letting it escape', async () => {
    mocks.getLastUsedPathForVolume.mockRejectedValue(new Error('store unavailable'))
    const { follow } = setup()
    await follow.init()

    ;(mocks.rootHandler as Handler<VolumeRootChanged>)(WIDENED)
    ;(mocks.forgetHandler as Handler<ServerForgotten>)({ volumeIds: [], shareListPaths: [] })
    await flush()

    expect(mocks.warn).toHaveBeenCalledTimes(2)
  })

  it('unsubscribes from all three events on cleanup, and only once', async () => {
    const { follow } = setup()
    await follow.init()

    follow.cleanup()
    follow.cleanup()

    expect(mocks.unlisten).toHaveBeenCalledTimes(3)
  })
})
