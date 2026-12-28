import { describe, it, expect, vi, beforeEach } from 'vitest'
import type { TabManager } from '../../tabs/tab-state-manager.svelte'
import type { VolumeInfo } from '../../types'
import type { NavigateIntent, NavigateResult } from './navigate'
import type { ReturnPoint } from './return-point'
import type { VolumeUnmounted } from '#lib/ipc/bindings.js'

const { getDefaultVolumeIdSpy, resolvePathVolumeSpy, pathExistsSpy, requestVolumeRefreshSpy, resolveValidPathSpy } =
  vi.hoisted(() => ({
    getDefaultVolumeIdSpy: vi.fn<() => Promise<string>>(),
    resolvePathVolumeSpy: vi.fn<() => Promise<{ volume: { id: string } | null }>>(),
    pathExistsSpy: vi.fn<() => Promise<boolean>>(),
    requestVolumeRefreshSpy: vi.fn(),
    resolveValidPathSpy: vi.fn<() => Promise<string | null>>(),
  }))

vi.mock('#lib/tauri-commands/index.js', () => ({
  getDefaultVolumeId: getDefaultVolumeIdSpy,
  resolvePathVolume: resolvePathVolumeSpy,
  pathExists: pathExistsSpy,
  DEFAULT_VOLUME_ID: 'root',
}))
vi.mock('#lib/stores/volume-store.svelte.js', () => ({ requestVolumeRefresh: requestVolumeRefreshSpy }))
vi.mock('../../navigation/path-resolution', () => ({ resolveValidPath: resolveValidPathSpy }))
vi.mock('#lib/logging/logger.js', () => ({
  getAppLogger: () => ({ warn: vi.fn(), info: vi.fn(), error: vi.fn(), debug: vi.fn() }),
}))

import { clearAllToasts, getToasts } from '#lib/ui/toast/index.js'
import { createEdgeFlowHandlers, type EdgeFlowHandlersDeps } from './edge-flow-handlers'

function makeTabMgr(unreachable: unknown): TabManager {
  return { tabs: [{ id: 't', unreachable }], activeTabId: 't' } as unknown as TabManager
}

function setup(opts: {
  returnPoint?: ReturnPoint
  volumes?: VolumeInfo[]
  volumeIdByPane?: Record<'left' | 'right', string>
  pathByPane?: Record<'left' | 'right', string>
  tabMgr?: TabManager
}) {
  const navigate = vi.fn<(i: NavigateIntent) => NavigateResult>(() => ({
    status: 'started',
    settled: Promise.resolve(),
  }))
  const followFocusedPane = vi.fn()
  const deps: EdgeFlowHandlersDeps = {
    navigate,
    getReturnPoint: () => opts.returnPoint ?? null,
    getPaneVolumeId: (p) => opts.volumeIdByPane?.[p] ?? 'root',
    getPanePath: (p) => opts.pathByPane?.[p] ?? '~',
    getTabMgr: () => opts.tabMgr ?? makeTabMgr(null),
    getVolumes: () => opts.volumes ?? [],
    followFocusedPane,
  }
  return { handlers: createEdgeFlowHandlers(deps), navigate, followFocusedPane }
}

/** A `volume-unmounted` event, by default for a volume somebody ejected. */
function left(event: Partial<VolumeUnmounted>): VolumeUnmounted {
  return { volumePath: '', volumeId: null, cause: 'onPurpose', ...event }
}

describe('createEdgeFlowHandlers', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    clearAllToasts()
    getDefaultVolumeIdSpy.mockResolvedValue('root')
    pathExistsSpy.mockResolvedValue(true)
  })

  describe('handleCancelLoading', () => {
    const shownA = { volumeId: 'root', path: '/a' }

    it('with a return point, returns there, selecting the folder the load was opening when it sits right inside', () => {
      const point = {
        tabId: 't',
        shown: shownA,
        historyIndex: 1,
        entry: shownA,
        ahead: { volumeId: 'root', path: '/a/b' },
      }
      const { handlers, navigate, followFocusedPane } = setup({ returnPoint: point })

      handlers.handleCancelLoading('left', {
        cancelled: { volumeId: 'root', path: '/a/b' },
        lastShown: { volumeId: 'root', path: '/elsewhere' },
      })

      expect(navigate).toHaveBeenCalledWith({
        pane: 'left',
        to: { returnTo: point },
        source: 'cancel',
        selectName: 'b',
      })
      expect(followFocusedPane).toHaveBeenCalled()
    })

    it('without one, re-lists the location the pane last showed, with the child under the cursor', () => {
      const { handlers, navigate } = setup({})

      handlers.handleCancelLoading('right', { cancelled: { volumeId: 'root', path: '/a/b' }, lastShown: shownA })

      expect(navigate).toHaveBeenCalledWith({ pane: 'right', to: { goTo: shownA }, source: 'cancel', selectName: 'b' })
    })

    it('selects nothing when the cancelled folder is not directly inside the shown one', () => {
      const { handlers, navigate } = setup({})

      handlers.handleCancelLoading('left', { cancelled: { volumeId: 'root', path: '/c/d' }, lastShown: shownA })

      expect(navigate).toHaveBeenCalledWith({ pane: 'left', to: { goTo: shownA }, source: 'cancel' })
    })

    it('a cancelled re-list of the shown folder keeps the entry that load was bringing under the cursor', () => {
      const { handlers, navigate } = setup({})

      handlers.handleCancelLoading('left', {
        cancelled: { volumeId: 'root', path: '/a', selectName: 'child' },
        lastShown: shownA,
      })

      expect(navigate).toHaveBeenCalledWith({
        pane: 'left',
        to: { goTo: shownA },
        source: 'cancel',
        selectName: 'child',
      })
    })

    it('stops a load the pane already switched away from, and does nothing more', () => {
      const { handlers, navigate, followFocusedPane } = setup({ volumeIdByPane: { left: 'network', right: 'root' } })

      handlers.handleCancelLoading('left', { cancelled: { volumeId: 'root', path: '/a/b' }, lastShown: shownA })

      expect(navigate).not.toHaveBeenCalled()
      expect(followFocusedPane).toHaveBeenCalled()
    })

    it('before anything was shown, walks up to the nearest valid parent with no history push', async () => {
      resolveValidPathSpy.mockResolvedValue('/a')
      const { handlers, navigate } = setup({})

      handlers.handleCancelLoading('left', { cancelled: { volumeId: 'root', path: '/a/b' }, lastShown: null })
      await vi.waitFor(() => {
        expect(navigate).toHaveBeenCalled()
      })

      expect(navigate).toHaveBeenCalledWith({
        pane: 'left',
        to: { selectVolume: { volumeId: 'root', path: '/a' } },
        source: 'cancel',
        pushHistory: false,
      })
    })

    it('walks up on the volume the load ran on, asking that volume', async () => {
      // Pre-fix the walk asked the boot disk about a phone's folders, heard "gone"
      // at every level, and landed the pane on the phone's root.
      resolveValidPathSpy.mockResolvedValue('adb://R58M/sdcard')
      const { handlers, navigate } = setup({
        volumes: [{ id: 'adb-phone', path: 'adb://R58M' } as VolumeInfo],
        volumeIdByPane: { left: 'adb-phone', right: 'root' },
      })

      handlers.handleCancelLoading('left', {
        cancelled: { volumeId: 'adb-phone', path: 'adb://R58M/sdcard/a' },
        lastShown: null,
      })
      await vi.waitFor(() => {
        expect(navigate).toHaveBeenCalled()
      })

      expect(resolveValidPathSpy).toHaveBeenCalledWith('adb://R58M/sdcard', {
        volumeRoot: 'adb://R58M',
        volumeId: 'adb-phone',
      })
    })
  })

  it('handleMtpFatalError falls back to the default volume at its path (history push)', async () => {
    getDefaultVolumeIdSpy.mockResolvedValue('root')
    const { handlers, navigate } = setup({
      volumes: [{ id: 'root', name: 'Root', path: '/' } as unknown as VolumeInfo],
    })

    await handlers.handleMtpFatalError('left', 'device gone')

    expect(navigate).toHaveBeenCalledWith({
      pane: 'left',
      to: { selectVolume: { volumeId: 'root', path: '/' } },
      source: 'fallback',
    })
  })

  it('handleRetryUnreachable clears unreachable, navigates, and refreshes volumes', async () => {
    resolvePathVolumeSpy.mockResolvedValue({ volume: { id: 'usb' } })
    const tabMgr = makeTabMgr({ originalPath: '/Volumes/USB/x' })
    const { handlers, navigate } = setup({ tabMgr })

    await handlers.handleRetryUnreachable('left')

    const tab = tabMgr.tabs[0] as unknown as { unreachable: unknown }
    expect(tab.unreachable).toBeNull()
    expect(navigate).toHaveBeenCalledWith({
      pane: 'left',
      to: { selectVolume: { volumeId: 'usb', path: '/Volumes/USB/x' } },
      source: 'fallback',
    })
    expect(requestVolumeRefreshSpy).toHaveBeenCalled()
  })

  it('handleRetryUnreachable keeps the banner, ready for another try, when the lookup breaks down', async () => {
    resolvePathVolumeSpy.mockRejectedValue(new Error('the bridge is gone'))
    const tabMgr = makeTabMgr({ originalPath: '/Volumes/USB/x' })
    const { handlers, navigate } = setup({ tabMgr })

    await handlers.handleRetryUnreachable('left')

    const tab = tabMgr.tabs[0] as unknown as { unreachable: unknown }
    expect(tab.unreachable).toEqual({ originalPath: '/Volumes/USB/x', retrying: false })
    expect(navigate).not.toHaveBeenCalled()
  })

  it('a Retry that breaks down after "Open home folder" leaves the home folder on screen', async () => {
    let breakDown: (e: Error) => void = () => {}
    resolvePathVolumeSpy.mockReturnValue(
      new Promise((_resolve, reject) => {
        breakDown = reject
      }),
    )
    getDefaultVolumeIdSpy.mockResolvedValue('root')
    const tabMgr = makeTabMgr({ originalPath: '/Volumes/USB/x' })
    const { handlers } = setup({ tabMgr })

    const retry = handlers.handleRetryUnreachable('left')
    await handlers.handleOpenHome('left')
    breakDown(new Error('the bridge is gone'))
    await retry

    const tab = tabMgr.tabs[0] as unknown as { unreachable: unknown }
    expect(tab.unreachable).toBeNull()
  })

  it('still takes a pane off a drive that left when asking for the default volume breaks down', async () => {
    getDefaultVolumeIdSpy.mockRejectedValue(new Error('the bridge is gone'))
    const { handlers, navigate } = setup({ volumeIdByPane: { left: 'usb', right: 'root' } })

    await handlers.handleVolumeUnmount(left({ volumeId: 'usb', volumePath: '/Volumes/USB' }))

    expect(navigate).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ pane: 'left', to: { selectVolume: { volumeId: 'root', path: '~' } } }),
    )
  })

  it('handleRetryUnreachable is a no-op when the tab is not unreachable', async () => {
    const { handlers, navigate } = setup({ tabMgr: makeTabMgr(null) })
    await handlers.handleRetryUnreachable('left')
    expect(navigate).not.toHaveBeenCalled()
  })

  it('handleOpenHome clears unreachable and navigates home on the default volume', async () => {
    getDefaultVolumeIdSpy.mockResolvedValue('root')
    const tabMgr = makeTabMgr({ originalPath: '/gone' })
    const { handlers, navigate } = setup({ tabMgr })

    await handlers.handleOpenHome('right')

    const tab = tabMgr.tabs[0] as unknown as { unreachable: unknown }
    expect(tab.unreachable).toBeNull()
    expect(navigate).toHaveBeenCalledWith({
      pane: 'right',
      to: { selectVolume: { volumeId: 'root', path: '~' } },
      source: 'fallback',
    })
  })

  it('handleVolumeUnmount redirects only affected panes, with no history push, falling back to / when home is gone', async () => {
    getDefaultVolumeIdSpy.mockResolvedValue('root')
    pathExistsSpy.mockResolvedValue(false)
    const { handlers, navigate } = setup({ volumeIdByPane: { left: 'usb', right: 'root' } })

    await handlers.handleVolumeUnmount(left({ volumeId: 'usb' }))

    expect(navigate).toHaveBeenCalledTimes(1)
    expect(navigate).toHaveBeenCalledWith({
      pane: 'left',
      to: { selectVolume: { volumeId: 'root', path: '/' } },
      source: 'fallback',
      pushHistory: false,
    })
  })

  it('handleVolumeUnmount by mount path alone moves only a pane under that path, though both share the id (#1492)', async () => {
    // `W:` mapped to the whole share `//testnas.local/media/`: one volume id, two roots. The letter
    // leaving leaves the share serving from its UNC root, so the UNC pane stays.
    const share = 'smb-testnas.local-445-media'
    const { handlers, navigate } = setup({
      volumeIdByPane: { left: share, right: share },
      pathByPane: { left: 'w:/open', right: '//testnas.local/media/open' },
    })

    await handlers.handleVolumeUnmount(left({ volumePath: 'W:/' }))

    expect(navigate).toHaveBeenCalledTimes(1)
    expect(navigate).toHaveBeenCalledWith({
      pane: 'left',
      to: { selectVolume: { volumeId: 'root', path: '~' } },
      source: 'fallback',
      pushHistory: false,
    })
  })

  it('handleVolumeUnmount by mount path moves a pane that walked onto the mount from another volume, by whole components', async () => {
    const { handlers, navigate } = setup({
      volumeIdByPane: { left: 'root', right: 'root' },
      pathByPane: { left: '/Volumes/USB/a', right: '/Volumes/USB-1/a' },
    })

    await handlers.handleVolumeUnmount(left({ volumePath: '/Volumes/USB' }))

    expect(navigate).toHaveBeenCalledTimes(1)
    expect(navigate).toHaveBeenCalledWith(expect.objectContaining({ pane: 'left' }))
  })

  it('handleVolumeUnmount with an empty mount path moves nothing', async () => {
    const { handlers, navigate } = setup({ pathByPane: { left: '/a', right: '~' } })

    await handlers.handleVolumeUnmount(left({ volumePath: '' }))

    expect(navigate).not.toHaveBeenCalled()
    expect(getDefaultVolumeIdSpy).not.toHaveBeenCalled()
  })

  describe('says which drive went', () => {
    const stick = { id: 'usb', name: 'TEST-STICK', path: 'W:/' } as VolumeInfo
    const pulled = left({ volumeId: 'usb', volumePath: 'W:/', cause: 'wentAway' })
    const shown = () => getToasts().map((toast) => toast.content)

    it('once, for both panes, in a toast that goes away by itself', async () => {
      const { handlers, navigate } = setup({ volumes: [stick], volumeIdByPane: { left: 'usb', right: 'usb' } })

      await handlers.handleVolumeUnmount(pulled)

      expect(navigate).toHaveBeenCalledTimes(2)
      expect(shown()).toEqual(['TEST-STICK was disconnected.'])
      expect(getToasts()[0].dismissal).toBe('transient')
    })

    it('once, though the mount watcher tells twice before the panes have moved', async () => {
      const { handlers } = setup({ volumes: [stick], volumeIdByPane: { left: 'usb', right: 'root' } })

      await Promise.all([handlers.handleVolumeUnmount(pulled), handlers.handleVolumeUnmount(pulled)])

      expect(shown()).toEqual(['TEST-STICK was disconnected.'])
    })

    it('by its path when only a mount of the volume went, or the list has let go of it', async () => {
      const share = 'smb-testnas.local-445-media'
      const { handlers } = setup({
        volumes: [{ id: share, name: 'media', path: 'W:/' } as VolumeInfo],
        volumeIdByPane: { left: share, right: 'usb' },
        pathByPane: { left: 'W:/open', right: '/Volumes/TEST-STICK/a' },
      })

      await handlers.handleVolumeUnmount(left({ volumePath: 'W:/', cause: 'wentAway' }))
      await handlers.handleVolumeUnmount(
        left({ volumeId: 'usb', volumePath: '/Volumes/TEST-STICK', cause: 'wentAway' }),
      )

      expect(shown()).toEqual(['W: was disconnected.', '/Volumes/TEST-STICK was disconnected.'])
    })

    it.each(['onPurpose', 'toldByOperation'] as const)(
      'never when it left as %s, though the panes go',
      async (cause) => {
        const { handlers, navigate } = setup({ volumes: [stick], volumeIdByPane: { left: 'usb', right: 'usb' } })

        await handlers.handleVolumeUnmount({ ...pulled, cause })

        expect(navigate).toHaveBeenCalledTimes(2)
        expect(shown()).toEqual([])
      },
    )

    /** A pane on `usb` whose store follows `navigate`, as the app's does. */
    function movingPane() {
      const place = { volumeId: 'usb', path: 'W:/open' }
      const history = { currentIndex: 0 }
      const tabMgr = { tabs: [{ id: 't', unreachable: null, history }], activeTabId: 't' } as unknown as TabManager
      const { handlers, navigate } = setup({
        volumes: [stick],
        volumeIdByPane: {
          get left() {
            return place.volumeId
          },
          right: 'root',
        },
        pathByPane: {
          get left() {
            return place.path
          },
          right: '~',
        },
        tabMgr,
      })
      const goTo = (volumeId: string, path: string) => {
        Object.assign(place, { volumeId, path })
        history.currentIndex += 1
      }
      navigate.mockImplementation((intent) => {
        if ('selectVolume' in intent.to) goTo(intent.to.selectVolume.volumeId, intent.to.selectVolume.path)
        return { status: 'started', settled: Promise.resolve() }
      })
      return { handlers, navigate, goTo }
    }
    const home = { volumeId: 'root', volumePath: '/', targetPath: '~', exact: true }

    it('also when the folder watcher moved the pane home before the mount watcher spoke, once', async () => {
      const { handlers, navigate } = movingPane()

      handlers.handleFellOffVolume('left', home)
      expect(shown()).toEqual([])
      await handlers.handleVolumeUnmount(pulled)
      expect(shown()).toEqual(['TEST-STICK was disconnected.'])
      expect(navigate).toHaveBeenCalledTimes(1)

      clearAllToasts()
      await handlers.handleVolumeUnmount(pulled)
      expect(shown()).toEqual([])
    })

    it('never for an eject the folder watcher saw first', async () => {
      const { handlers } = movingPane()

      handlers.handleFellOffVolume('left', home)
      await handlers.handleVolumeUnmount({ ...pulled, cause: 'onPurpose' })

      expect(shown()).toEqual([])
    })

    it('never once the pane went elsewhere, or for another drive', async () => {
      const { handlers, goTo } = movingPane()

      handlers.handleFellOffVolume('left', home)
      await handlers.handleVolumeUnmount({ ...pulled, volumeId: 'other', volumePath: 'X:/' })
      expect(shown()).toEqual([])
      goTo('root', '/tmp')
      await handlers.handleVolumeUnmount(pulled)
      expect(shown()).toEqual([])
    })

    it('never when no pane was on it', async () => {
      const { handlers } = setup({ volumes: [stick] })

      await handlers.handleVolumeUnmount(pulled)

      expect(shown()).toEqual([])
    })
  })
})
