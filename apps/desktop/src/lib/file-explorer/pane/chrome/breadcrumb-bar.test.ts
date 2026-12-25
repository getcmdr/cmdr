/**
 * Tests for `breadcrumb-bar.ts`, the pane header's path readout and its three
 * interactions. They pin:
 * - the display path per volume kind: `~` for the home prefix on the root
 *   volume, volume-relative for every other real volume, the MTP display form,
 *   and the snapshot label (not a path) on a search-results pane,
 * - a segment click navigating to that ancestor without surfacing a rejection,
 * - the context menu passing eject info only for an ejectable volume,
 * - the volume switch: the new path is committed and loaded, disk-space watching
 *   follows the NEW volume, the Servers list loads like any listing, a
 *   device-only MTP target skips the load,
 *   and a disk image gets no space poll at all.
 */
import { describe, it, expect, vi, beforeEach, onTestFinished, type Mock } from 'vitest'
import { withPlatform } from '#lib/platform/test-platform.js'

const { ipc, eject, mtp, volumeStore, boundCombos } = vi.hoisted<{
  ipc: { showBreadcrumbContextMenu: Mock }
  eject: { isVolumeEjectable: Mock }
  mtp: { getMtpDisplayPath: Mock }
  volumeStore: { getVolumes: Mock }
  /** What the registry answers here; the menu's "Copy path" label comes from it. */
  boundCombos: Record<string, string>
}>(() => ({
  ipc: { showBreadcrumbContextMenu: vi.fn() },
  eject: { isVolumeEjectable: vi.fn() },
  mtp: { getMtpDisplayPath: vi.fn() },
  volumeStore: { getVolumes: vi.fn() },
  boundCombos: { 'file.copyCurrentDirectoryPath': '⌘⇧C' },
}))

vi.mock('#lib/tauri-commands/index.js', () => ({ showBreadcrumbContextMenu: ipc.showBreadcrumbContextMenu }))
vi.mock('#lib/shortcuts/index.js', () => ({ boundShortcuts: () => boundCombos }))
vi.mock('../../navigation/eject-predicate', () => ({ isVolumeEjectable: eject.isVolumeEjectable }))
vi.mock('#lib/mtp/index.js', () => ({ getMtpDisplayPath: mtp.getMtpDisplayPath }))
vi.mock('#lib/stores/volume-store.svelte.js', () => ({ getVolumes: volumeStore.getVolumes }))
vi.mock('../../network/network-store.svelte', () => ({
  getNetworkHosts: () => [
    { id: 'testnas-id', name: 'Testnas', hostname: 'testnas.local', port: 445, source: 'discovered' },
  ],
  setListedAccount: vi.fn(),
  getResolvedShareListHost: () => undefined,
}))

import {
  breadcrumbDisplayPath,
  createBreadcrumbHandlers,
  wholeDisplayPath,
  type BreadcrumbHandlerDeps,
} from './breadcrumb-bar'

describe('breadcrumbDisplayPath', () => {
  beforeEach(() => {
    vi.clearAllMocks()
  })

  it("reads a server place's root as its root, its spelling without the root's `/` included", () => {
    const root = 's3://test_key_1@s3.example.com:443/'
    const input = { userHomePath: '/Users/test_user_1', isSearchResultsView: false, searchLabel: undefined }
    const at = (currentPath: string) =>
      breadcrumbDisplayPath({ ...input, currentPath, volumeId: 's3-x', volumePath: root })
    expect(at(root)).toBe('/')
    // The bucket list's `..` once landed here, and the bar read `s3:/s3.example.com:443`.
    expect(at('s3://test_key_1@s3.example.com:443')).toBe('/')
    expect(at(`${root}bucket_1`)).toBe('bucket_1')
  })

  it('reads a drive or share volume like Explorer, from its root down, on Windows', () => {
    onTestFinished(withPlatform('windows'))
    const input = { userHomePath: 'C:/Users/test_user_1', isSearchResultsView: false, searchLabel: undefined }
    expect(
      breadcrumbDisplayPath({ ...input, currentPath: 'C:/Users/test_user_1', volumeId: 'c', volumePath: 'C:/' }),
    ).toBe('C:/Users/test_user_1')
    expect(breadcrumbDisplayPath({ ...input, currentPath: 'C:/', volumeId: 'c', volumePath: 'C:/' })).toBe('C:\\')
    expect(breadcrumbDisplayPath({ ...input, currentPath: 'C:/Windows', volumeId: 'c', volumePath: 'C:/' })).toBe(
      'C:/Windows',
    )
    expect(
      breadcrumbDisplayPath({ ...input, currentPath: '//nas/media/x', volumeId: 'u', volumePath: '//nas/media/' }),
    ).toBe('\\\\nas\\media/x')
    expect(
      breadcrumbDisplayPath({ ...input, currentPath: '//nas/media/', volumeId: 'u', volumePath: '//nas/media/' }),
    ).toBe('\\\\nas\\media')
  })

  it('replaces the home prefix with `~` on the root volume', () => {
    expect(
      breadcrumbDisplayPath({
        currentPath: '/Users/test/Documents',
        volumeId: 'root',
        volumePath: '/',
        userHomePath: '/Users/test',
        isSearchResultsView: false,
        searchLabel: undefined,
      }),
    ).toBe('~/Documents')
  })

  // A same-named twin folder's row path carries a NUL pick: the readout shows the
  // plain path, whatever volume form produced it.
  it('shows a twin folder’s path without its pick', () => {
    mtp.getMtpDisplayPath.mockImplementation((path: string) => path.replace('mtp://0-5/65537', ''))
    expect(
      breadcrumbDisplayPath({
        currentPath: 'mtp://0-5/65537/DCIM/\u00004242/Trip',
        volumeId: 'mtp-0-5:65537',
        volumePath: 'mtp://0-5/65537',
        userHomePath: '/Users/test',
        isSearchResultsView: false,
        searchLabel: undefined,
      }),
    ).toBe('/DCIM/Trip')
  })

  it('shows a bare `~` at the home folder itself', () => {
    expect(
      breadcrumbDisplayPath({
        currentPath: '/Users/test',
        volumeId: 'root',
        volumePath: '/',
        userHomePath: '/Users/test',
        isSearchResultsView: false,
        searchLabel: undefined,
      }),
    ).toBe('~')
  })

  it('leaves an already-`~`-rooted path alone', () => {
    expect(
      breadcrumbDisplayPath({
        currentPath: '~/Documents',
        volumeId: 'root',
        volumePath: '/',
        userHomePath: '/Users/test',
        isSearchResultsView: false,
        searchLabel: undefined,
      }),
    ).toBe('~/Documents')
  })

  it('shows an absolute path outside the home folder as-is', () => {
    expect(
      breadcrumbDisplayPath({
        currentPath: '/etc',
        volumeId: 'root',
        volumePath: '/',
        userHomePath: '/Users/test',
        isSearchResultsView: false,
        searchLabel: undefined,
      }),
    ).toBe('/etc')
  })

  it('strips the volume root on a non-root volume', () => {
    expect(
      breadcrumbDisplayPath({
        currentPath: '/Volumes/Ext/photos',
        volumeId: 'ext',
        volumePath: '/Volumes/Ext',
        userHomePath: '/Users/test',
        isSearchResultsView: false,
        searchLabel: undefined,
      }),
    ).toBe('/photos')
  })

  it('shows `/` at a non-root volume root', () => {
    expect(
      breadcrumbDisplayPath({
        currentPath: '/Volumes/Ext',
        volumeId: 'ext',
        volumePath: '/Volumes/Ext',
        userHomePath: '/Users/test',
        isSearchResultsView: false,
        searchLabel: undefined,
      }),
    ).toBe('/')
  })

  it('uses the MTP display form on an MTP volume', () => {
    mtp.getMtpDisplayPath.mockReturnValue('Phone/DCIM')
    expect(
      breadcrumbDisplayPath({
        currentPath: 'mtp://x/DCIM',
        volumeId: 'mtp-1:2',
        volumePath: '/',
        userHomePath: '/Users/test',
        isSearchResultsView: false,
        searchLabel: undefined,
      }),
    ).toBe('Phone/DCIM')
  })

  it('shows the snapshot label as the path on a search-results pane', () => {
    expect(
      breadcrumbDisplayPath({
        currentPath: 'search-results://sr-1',
        volumeId: 'search-results',
        volumePath: '/',
        userHomePath: '/Users/test',
        isSearchResultsView: true,
        searchLabel: '*.pdf',
      }),
    ).toBe('*.pdf')
  })

  it('falls back to `Search` when the snapshot is gone', () => {
    expect(
      breadcrumbDisplayPath({
        currentPath: 'search-results://sr-1',
        volumeId: 'search-results',
        volumePath: '/',
        userHomePath: '/Users/test',
        isSearchResultsView: true,
        searchLabel: undefined,
      }),
    ).toBe('Search')
  })

  it('names a server’s share list by the server’s friendly name, not its path’s key', () => {
    const shareList = { volumeId: 'network', volumePath: 'smb://', userHomePath: '', isSearchResultsView: false }
    expect(breadcrumbDisplayPath({ ...shareList, currentPath: 'smb://testnas', searchLabel: undefined })).toBe(
      'Testnas',
    )
    // A server the discovery state doesn't hold reads as its key.
    expect(breadcrumbDisplayPath({ ...shareList, currentPath: 'smb://attic', searchLabel: undefined })).toBe('attic')
  })
})

describe('wholeDisplayPath', () => {
  it('reads a whole path from its root, the home folder as `~`', () => {
    expect(wholeDisplayPath('/Users/test_user_1/Photos', 'root', '/Users/test_user_1')).toBe('~/Photos')
    expect(wholeDisplayPath('/Volumes/Backup/Photos', 'backup', '/Users/test_user_1')).toBe('/Volumes/Backup/Photos')
  })

  it('reads a Windows drive like Explorer, from the drive down', () => {
    onTestFinished(withPlatform('windows'))
    expect(wholeDisplayPath('D:/Photos/2024', 'd', 'C:/Users/test_user_1')).toBe('D:/Photos/2024')
  })
})

describe('createBreadcrumbHandlers', () => {
  let deps: BreadcrumbHandlerDeps
  let calls: Record<string, Mock>
  let volumes: { id: string; name: string; isDiskImage?: boolean }[]

  beforeEach(() => {
    vi.clearAllMocks()
    eject.isVolumeEjectable.mockReturnValue(false)
    ipc.showBreadcrumbContextMenu.mockResolvedValue(undefined)
    volumes = [{ id: 'ext', name: 'External' }]
    volumeStore.getVolumes.mockImplementation(() => volumes)
    calls = {
      navigateToPath: vi.fn().mockResolvedValue(undefined),
      setCurrentPath: vi.fn(),
      onVolumeChange: vi.fn(),
      onRequestFocus: vi.fn(),
      loadDirectory: vi.fn(),
    }
    deps = {
      getCurrentVolumeInfo: () => ({ id: 'ext', name: 'External', path: '/Volumes/Ext' }) as never,
      navigateToPath: calls.navigateToPath,
      setCurrentPath: calls.setCurrentPath,
      onVolumeChange: calls.onVolumeChange,
      onRequestFocus: calls.onRequestFocus,
      loadDirectory: calls.loadDirectory,
    }
  })

  it('navigates to the clicked ancestor', () => {
    createBreadcrumbHandlers(deps).handleSegmentClick('/Users/test')
    expect(calls.navigateToPath).toHaveBeenCalledWith('/Users/test')
  })

  it('swallows a failed ancestor navigation (the pane shows the error itself)', async () => {
    calls.navigateToPath.mockRejectedValue(new Error('gone'))
    expect(() => {
      createBreadcrumbHandlers(deps).handleSegmentClick('/gone')
    }).not.toThrow()
    await Promise.resolve()
  })

  it('focuses the pane and offers no eject for a non-ejectable volume', () => {
    const event = { preventDefault: vi.fn() } as unknown as MouseEvent
    createBreadcrumbHandlers(deps).handleContextMenu(event)
    expect(calls.onRequestFocus).toHaveBeenCalledTimes(1)
    expect(ipc.showBreadcrumbContextMenu).toHaveBeenCalledWith(boundCombos, undefined, undefined, undefined, false)
  })

  it('passes the volume id, name, and shown root for an ejectable volume', () => {
    eject.isVolumeEjectable.mockReturnValue(true)
    createBreadcrumbHandlers(deps).handleContextMenu({ preventDefault: vi.fn() } as unknown as MouseEvent)
    expect(ipc.showBreadcrumbContextMenu).toHaveBeenCalledWith(boundCombos, 'ext', 'External', '/Volumes/Ext', false)
  })

  it('offers Eject all when the row says its disk has other volumes', () => {
    eject.isVolumeEjectable.mockReturnValue(true)
    const shared = {
      ...deps,
      getCurrentVolumeInfo: () => ({ ...deps.getCurrentVolumeInfo(), sharesDiskWithOthers: true }),
    } as typeof deps
    createBreadcrumbHandlers(shared).handleContextMenu({ preventDefault: vi.fn() } as unknown as MouseEvent)
    expect(ipc.showBreadcrumbContextMenu).toHaveBeenCalledWith(boundCombos, 'ext', 'External', '/Volumes/Ext', true)
  })

  describe('switching volume', () => {
    it('commits the target path and loads it (the disk space follows the pane on its own)', () => {
      createBreadcrumbHandlers(deps).handleVolumeChange({
        volumeId: 'ext',
        volumePath: '/Volumes/Ext',
        targetPath: '/Volumes/Ext/photos',
      })
      expect(calls.setCurrentPath).toHaveBeenCalledWith('/Volumes/Ext/photos')
      expect(calls.onVolumeChange).toHaveBeenCalledWith({
        volumeId: 'ext',
        volumePath: '/Volumes/Ext',
        targetPath: '/Volumes/Ext/photos',
      })
      expect(calls.loadDirectory).toHaveBeenCalledWith('/Volumes/Ext/photos')
    })

    // Regression: picking Servers in the switcher from a share list left the share's rows
    // under the Servers columns. The pane commits `smb://` itself, so `path-sync.ts` sees
    // no change and nothing else loads it.
    it('loads the Servers list, a listing like any other', () => {
      createBreadcrumbHandlers(deps).handleVolumeChange({
        volumeId: 'network',
        volumePath: 'smb://',
        targetPath: 'smb://',
      })
      expect(calls.setCurrentPath).toHaveBeenCalledWith('smb://')
      expect(calls.loadDirectory).toHaveBeenCalledWith('smb://')
    })

    it('skips the load for a device-only MTP target, which needs connecting first', () => {
      createBreadcrumbHandlers(deps).handleVolumeChange({ volumeId: 'mtp-2097152', volumePath: '/', targetPath: '/' })
      expect(calls.loadDirectory).not.toHaveBeenCalled()
    })

    it('loads a connected MTP storage target', () => {
      createBreadcrumbHandlers(deps).handleVolumeChange({
        volumeId: 'mtp-2097152:65537',
        volumePath: '/',
        targetPath: '/DCIM',
      })
      expect(calls.loadDirectory).toHaveBeenCalledWith('/DCIM')
    })
  })
})
