/**
 * A pane's side of a server's share list (`share-list-pane.svelte.ts`): Enter on a share
 * mounts it (with no credential of the frontend's own), a door's arrival lands once the
 * list does, and a sign-in refusal asks for an account only on a share list the person
 * opened, once.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { flushSync } from 'svelte'
import type { FileEntry, FriendlyError, NetworkHost } from '../../types'

const h = vi.hoisted(() => ({
  mountNetworkShare: vi.fn(),
  shareListHost: vi.fn((_path: string): Promise<NetworkHost | null> => Promise.resolve(null)),
  resolved: new Map<string, NetworkHost>(),
  findFileIndex: vi.fn(),
  getFileAt: vi.fn(),
  getSelectionSnapshot: vi.fn(),
  askToSignInToList: vi.fn(),
  showShareParentHintOnce: vi.fn(),
  addToast: vi.fn(() => 'id'),
  openSignInSheet: vi.fn(),
  hosts: [] as NetworkHost[],
}))

vi.mock('#lib/tauri-commands/index.js', () => ({
  mountNetworkShare: h.mountNetworkShare,
  findFileIndex: h.findFileIndex,
  getFileAt: h.getFileAt,
  getSelectionSnapshot: h.getSelectionSnapshot,
  newServerAttemptId: () => 'attempt-1',
  cancelServerConnect: vi.fn(() => Promise.resolve(true)),
  resolvePathVolume: vi.fn(() => Promise.resolve({ volume: null })),
  saveSmbCredentials: vi.fn(() => Promise.resolve()),
  setSmbAccountPreference: vi.fn(() => Promise.resolve(true)),
  shareListHost: h.shareListHost,
  getUsernameHint: vi.fn(() => Promise.resolve(null)),
  getKnownShareByName: vi.fn(() => Promise.resolve(null)),
}))
vi.mock('../../network/network-store.svelte', () => ({
  getNetworkHosts: () => h.hosts,
  setListedAccount: vi.fn(),
  getResolvedShareListHost: (path: string) => h.resolved.get(path),
  noteResolvedShareListHost: (path: string, host: NetworkHost) => h.resolved.set(path, host),
}))
vi.mock('../../network/share-list-sign-in', () => ({ askToSignInToList: h.askToSignInToList }))
vi.mock('../../network/share-parent-hint', () => ({ showShareParentHintOnce: h.showShareParentHintOnce }))
vi.mock('#lib/ui/toast/index.js', () => ({ addToast: h.addToast }))
vi.mock('#lib/settings/network-settings.js', () => ({ getMountTimeoutMs: () => 15000 }))
vi.mock('#lib/servers/sign-in-sheet-state.svelte.js', () => ({ openSignInSheet: h.openSignInSheet }))

import { createShareListPane, type ShareListPane } from './share-list-pane.svelte'
import { MountFailure } from '../../network/mount-error'
import { createPaneRowState } from '../listing/pane-row-state'
import { dropShareListArrivalOff, queueShareListArrival, shareListArrivalFor } from './share-list-arrival.svelte'

const testnas: NetworkHost = {
  id: 'testnas-id',
  name: 'Testnas',
  hostname: 'testnas.local',
  ipAddress: '192.168.50.10',
  port: 445,
  source: 'discovered',
}

function shareRow(name: string): FileEntry {
  return {
    name,
    path: `smb://testnas/${name}`,
    isDirectory: true,
    isSymlink: false,
    permissions: 0,
    owner: '',
    group: '',
    iconId: 'dir',
    shareMeta: { description: null, saved: null },
  }
}

const signInRefusal: FriendlyError = {
  category: 'needs_action',
  title: 'Sign in to Testnas',
  explanation: '',
  suggestion: '',
  rawDetail: '',
  retryHint: false,
  actionKind: 'sign_in_to_server',
  listingReason: 'shareListSignIn',
  shareListRefusal: { type: 'auth_required', message: '' },
}

let dispose: (() => void) | undefined
afterEach(() => {
  dispose?.()
  dispose = undefined
})

beforeEach(() => {
  vi.clearAllMocks()
  h.hosts = [testnas]
  h.resolved.clear()
  dropShareListArrivalOff('left', 'nowhere')
  h.mountNetworkShare.mockReturnValue(new Promise(() => {}))
  h.findFileIndex.mockResolvedValue(0)
  h.getFileAt.mockResolvedValue(shareRow('public'))
  h.getSelectionSnapshot.mockResolvedValue({ paths: [], fileCount: 0, folderCount: 0 })
})

function create(initial: { volumeId?: string; path?: string } = {}) {
  const state = $state({
    volumeId: initial.volumeId ?? 'network',
    path: initial.path ?? 'smb://testnas',
    friendly: null as FriendlyError | null,
    failed: false,
  })
  const deps = {
    moveCursorTo: vi.fn(),
    relist: vi.fn(),
    focusSignIn: vi.fn(),
    onVolumeChange: vi.fn(),
    syncMcp: vi.fn(),
  }
  const rowState = createPaneRowState({
    getListingId: () => 'listing-1',
    getLoading: () => false,
    getOperationActive: () => false,
    getIncludeHidden: () => false,
  })
  rowState.initialize()
  let pane!: ShareListPane
  dispose = $effect.root(() => {
    pane = createShareListPane({
      getPaneId: () => 'left',
      getVolumeId: () => state.volumeId,
      getCurrentPath: () => state.path,
      getRowState: () => rowState,
      getFriendlyError: () => state.friendly,
      getListingFailed: () => state.failed,
      ...deps,
    })
  })
  flushSync()
  return { pane, state, ...deps }
}

describe('Enter on a share', () => {
  it('mounts it, with no credential of the frontend’s own (the backend signs in)', () => {
    const { pane } = create()
    expect(pane.openShare(shareRow('public'))).toBe(true)
    const [server, share, username, password] = h.mountNetworkShare.mock.calls[0] as unknown[]
    expect([server, share, username, password]).toEqual(['192.168.50.10', 'public', null, null])
  })

  it('starts nothing while a mount already runs, and leaves `..` and other panes’ rows alone', () => {
    const { pane } = create()
    pane.openShare(shareRow('public'))
    flushSync()
    expect(pane.openShare(shareRow('media')), 'the wait owns the row').toBe(true)
    expect(h.mountNetworkShare).toHaveBeenCalledOnce()

    expect(pane.openShare({ ...shareRow('..'), name: '..' })).toBe(false)
    expect(create({ volumeId: 'root', path: '/Users/test_user_1' }).pane.openShare(shareRow('docs'))).toBe(false)
  })
})

describe('a door’s arrival', () => {
  it('opens the server’s share list from a door, queuing what to do once it lands', () => {
    const { pane, onVolumeChange } = create({ path: 'smb://' })
    pane.openServer(testnas, { mount: 'public' })
    expect(onVolumeChange).toHaveBeenCalledWith({
      volumeId: 'network',
      volumePath: 'smb://',
      targetPath: 'smb://testnas',
      exact: true,
    })
    expect(shareListArrivalFor('left')).toMatchObject({ path: 'smb://testnas', origin: 'smb://', mount: 'public' })
  })

  /** A Servers row IS a door: Enter on it is the person opening that server, so its refusal asks once. */
  it('queues an arrival for a Servers row that opens a share list, then lets the folder open run', () => {
    const { pane } = create({ path: 'smb://' })
    const serverRow = { ...shareRow('Testnas'), path: 'smb://testnas', shareMeta: undefined }
    expect(pane.openShare(serverRow), 'the generic folder open takes the pane there').toBe(false)
    expect(shareListArrivalFor('left')).toMatchObject({ path: 'smb://testnas', origin: 'smb://' })
  })

  it('mounts the queued share once the list lands, and once only', async () => {
    const { pane } = create()
    queueShareListArrival('left', { path: 'smb://testnas', origin: 'smb://', mount: 'public' })
    pane.landed('smb://testnas')
    await vi.waitFor(() => {
      expect(h.mountNetworkShare).toHaveBeenCalledOnce()
    })
    pane.landed('smb://testnas')
    await Promise.resolve()
    expect(h.mountNetworkShare).toHaveBeenCalledOnce()
  })

  it('mounts it when the listing lands under Rust’s spelling of the same share list (a trailing `/`)', async () => {
    // Regression anchor: the landed path was compared byte-for-byte with the pane's, so
    // "Copy path between panes" spent the queued share and mounted nothing.
    const { pane } = create()
    queueShareListArrival('left', { path: 'smb://testnas', origin: '/Users/test_user_1', mount: 'public' })
    pane.landed('smb://testnas/')
    await vi.waitFor(() => {
      expect(h.mountNetworkShare).toHaveBeenCalledOnce()
    })
  })

  it('mounts the share it was asked for when the list changes between finding its row and reading it', async () => {
    // `backup` appears above `public` right after the lookup, so row 0 is another share by the read.
    const rows = ['public']
    h.findFileIndex.mockImplementation((_id: string, name: string) => {
      const index = rows.indexOf(name)
      if (rows.length === 1) rows.unshift('backup')
      return Promise.resolve(index)
    })
    h.getFileAt.mockImplementation((_id: string, index: number) => Promise.resolve(shareRow(rows[index])))
    h.getSelectionSnapshot.mockRejectedValueOnce(new Error('changed'))
    const { pane } = create()
    queueShareListArrival('left', { path: 'smb://testnas', origin: 'smb://', mount: 'public' })
    pane.landed('smb://testnas')
    await vi.waitFor(() => {
      expect(h.mountNetworkShare).toHaveBeenCalledOnce()
    })
    expect(JSON.stringify(h.mountNetworkShare.mock.lastCall)).toContain('public')
    expect(JSON.stringify(h.mountNetworkShare.mock.lastCall)).not.toContain('backup')
  })

  it('asks the backend nothing when a host here stands for the listed server', () => {
    const { pane } = create()
    pane.landed('smb://testnas')
    expect(h.shareListHost).not.toHaveBeenCalled()
  })

  it('learns the host the backend listed under for a server discovery doesn’t list, so the list names it', async () => {
    // A server saved without contact: discovery never lists it, only the backend's resolver.
    h.shareListHost.mockResolvedValueOnce({ ...testnas, id: 'manual-Testnas2-445', name: 'Testnas2', source: 'manual' })
    const { pane } = create({ path: 'smb://testnas2' })
    pane.landed('smb://testnas2')
    expect(h.shareListHost).toHaveBeenCalledWith('smb://testnas2')
    await vi.waitFor(() => {
      expect(pane.label).toBe('Testnas2')
    })
  })

  it('says the share wasn’t found on a list that lacks it, and mounts nothing', async () => {
    h.findFileIndex.mockResolvedValue(null)
    const { pane } = create()
    queueShareListArrival('left', { path: 'smb://testnas', origin: 'smb://', mount: 'missing' })
    pane.landed('smb://testnas')
    await vi.waitFor(() => {
      expect(h.addToast).toHaveBeenCalledWith(expect.stringContaining('missing'), { level: 'warn' })
    })
    expect(h.mountNetworkShare).not.toHaveBeenCalled()
  })

  /** cmdr-reports#134: a server never lists a hidden share (`C$`), so the list can't say it's missing. */
  it('mounts a hidden share the list doesn’t show, and says nothing about it missing', async () => {
    h.findFileIndex.mockResolvedValue(null)
    const { pane } = create()
    queueShareListArrival('left', { path: 'smb://testnas', origin: 'smb://', mount: 'C$' })
    pane.landed('smb://testnas')
    await vi.waitFor(() => {
      expect(h.mountNetworkShare).toHaveBeenCalledOnce()
    })
    const [, share] = h.mountNetworkShare.mock.calls[0] as unknown[]
    expect(share).toBe('C$')
    expect(h.addToast).not.toHaveBeenCalled()
  })

  /** A typed `smb://testnas/a%41` names `aA`, but a share really called `a%41` keeps working. */
  it('mounts the share as typed when the decoded name isn’t on the list but the typed one is', async () => {
    h.findFileIndex.mockImplementation((_listingId: string, name: string) =>
      Promise.resolve(name === 'a%41' ? 3 : null),
    )
    h.getFileAt.mockResolvedValue(shareRow('a%41'))
    const { pane } = create()
    queueShareListArrival('left', { path: 'smb://testnas', origin: 'smb://', mount: 'aA', mountAsTyped: 'a%41' })
    pane.landed('smb://testnas')
    await vi.waitFor(() => {
      expect(h.mountNetworkShare).toHaveBeenCalledOnce()
    })
    const [, share] = h.mountNetworkShare.mock.calls[0] as unknown[]
    expect(share).toBe('a%41')
    expect(h.addToast).not.toHaveBeenCalled()
  })

  it('mounts the decoded name when the list has it, ❌ never the typed spelling', async () => {
    h.findFileIndex.mockImplementation((_listingId: string, name: string) => Promise.resolve(name === 'aA' ? 2 : null))
    h.getFileAt.mockResolvedValue(shareRow('aA'))
    const { pane } = create()
    queueShareListArrival('left', { path: 'smb://testnas', origin: 'smb://', mount: 'aA', mountAsTyped: 'a%41' })
    pane.landed('smb://testnas')
    await vi.waitFor(() => {
      expect(h.mountNetworkShare).toHaveBeenCalledOnce()
    })
    const [, share] = h.mountNetworkShare.mock.calls[0] as unknown[]
    expect(share).toBe('aA')
  })

  /** A Finder-style `smb://nas/C%24` decodes to `C$`, a hidden share the list never shows. */
  it('mounts a decoded hidden share the list doesn’t show', async () => {
    h.findFileIndex.mockResolvedValue(null)
    const { pane } = create()
    queueShareListArrival('left', { path: 'smb://testnas', origin: 'smb://', mount: 'C$', mountAsTyped: 'C%24' })
    pane.landed('smb://testnas')
    await vi.waitFor(() => {
      expect(h.mountNetworkShare).toHaveBeenCalledOnce()
    })
    const [, share] = h.mountNetworkShare.mock.calls[0] as unknown[]
    expect(share).toBe('C$')
  })

  it('keeps the share through an error screen, for the re-list a sign-in runs', async () => {
    const { pane, state } = create()
    queueShareListArrival('left', { path: 'smb://testnas', origin: 'smb://', mount: 'public' })
    state.failed = true
    pane.landed('smb://testnas')
    await Promise.resolve()
    expect(shareListArrivalFor('left')).not.toBeNull()
    expect(h.mountNetworkShare).not.toHaveBeenCalled()
  })

  it('puts the cursor on the share `..` came out of (`..` is row 0), and explains where it went', async () => {
    h.findFileIndex.mockResolvedValue(2)
    const { pane, moveCursorTo } = create()
    const land = { volumeId: 'smb-testnas-media', hostId: 'testnas-id', shareName: 'media', serverLabel: 'Testnas' }
    queueShareListArrival('left', { path: 'smb://testnas', origin: '/Volumes/media', land })
    pane.landed('smb://testnas')
    await vi.waitFor(() => {
      expect(moveCursorTo).toHaveBeenCalledWith(3)
    })
    expect(h.showShareParentHintOnce).toHaveBeenCalledWith(land)
    expect(h.mountNetworkShare).not.toHaveBeenCalled()
  })

  /**
   * Regression anchor (#1412): a pinned tab's `..` out of a share opens the share list in a
   * NEW tab, whose pane is a fresh component (`{#key activeTabId}`). The landing the old
   * pane queued must reach the new one: cursor on the source share, and the hint.
   */
  it('lands a pinned tab’s `..` in the new tab’s fresh pane, cursor on the share and the hint shown', async () => {
    h.findFileIndex.mockResolvedValue(2)
    const pinned = create({ volumeId: 'smb-testnas-media', path: '/Volumes/media' })
    const land = { volumeId: 'smb-testnas-media', hostId: 'testnas-id', shareName: 'media', serverLabel: 'Testnas' }
    pinned.pane.openServer(testnas, { land })
    // The pinned tab's pane goes away; the new unpinned tab mounts its own on the share list.
    dispose?.()
    dispose = undefined
    const fresh = create({ path: 'smb://testnas' })
    fresh.pane.noteListingStarted('smb://testnas')
    fresh.pane.landed('smb://testnas')
    await vi.waitFor(() => {
      expect(fresh.moveCursorTo).toHaveBeenCalledWith(3)
    })
    expect(h.showShareParentHintOnce).toHaveBeenCalledWith(land)
    expect(pinned.moveCursorTo).not.toHaveBeenCalled()
  })
})

describe('a sign-in refusal', () => {
  // The in-pane sign-in state is the honest "you're not signed in" place: Cancel leaves the
  // pane on it, with focus on its Sign in (Enter asks again, ⌘[ goes back), ❌ not on Servers.
  it('asks once on a share list the person opened, and a cancel stays on its Sign in', async () => {
    h.askToSignInToList.mockResolvedValue({ kind: 'cancelled' })
    const { state, focusSignIn, onVolumeChange, relist } = create()
    queueShareListArrival('left', { path: 'smb://testnas', origin: 'smb://' })
    state.friendly = signInRefusal
    flushSync()
    await vi.waitFor(() => {
      expect(focusSignIn).toHaveBeenCalledOnce()
    })
    expect(onVolumeChange).not.toHaveBeenCalled()
    expect(relist).not.toHaveBeenCalled()
    expect(h.askToSignInToList).toHaveBeenCalledExactlyOnceWith('smb://testnas', { type: 'auth_required', message: '' })

    // A repaint of the same refusal asks nothing.
    state.friendly = { ...signInRefusal }
    flushSync()
    expect(h.askToSignInToList).toHaveBeenCalledOnce()
  })

  it('re-lists once the sheet listed the server', async () => {
    h.askToSignInToList.mockResolvedValue({
      kind: 'listed',
      result: { shares: [], authMode: 'creds_required', fromCache: false },
    })
    const { state, relist } = create()
    queueShareListArrival('left', { path: 'smb://testnas', origin: 'smb://' })
    state.friendly = signInRefusal
    flushSync()
    await vi.waitFor(() => {
      expect(relist).toHaveBeenCalledOnce()
    })
  })

  it('asks nothing on a share list no door opened (a tab coming back into view)', () => {
    const { state } = create()
    state.friendly = signInRefusal
    flushSync()
    expect(h.askToSignInToList).not.toHaveBeenCalled()
  })

  it('asks again on a listing the pane was asked to run (Retry, an account door)', async () => {
    h.askToSignInToList.mockResolvedValue(null)
    const { pane, state } = create()
    pane.noteListingStarted('smb://testnas')
    state.friendly = signInRefusal
    flushSync()
    await vi.waitFor(() => {
      expect(h.askToSignInToList).toHaveBeenCalledOnce()
    })
    state.friendly = null
    flushSync()
    pane.noteListingStarted('smb://testnas')
    state.friendly = { ...signInRefusal }
    flushSync()
    await vi.waitFor(() => {
      expect(h.askToSignInToList).toHaveBeenCalledTimes(2)
    })
  })

  it('names the server by its friendly label for the error screen', () => {
    expect(create().pane.label).toBe('Testnas')
    expect(create({ path: 'smb://' }).pane.label).toBeUndefined()
  })
})

describe('a refused mount', () => {
  async function refused() {
    h.mountNetworkShare.mockRejectedValue(new MountFailure({ type: 'host_unreachable', server: 'testnas.local' }))
    const created = create()
    created.pane.openShare(shareRow('public'))
    await vi.waitFor(() => {
      expect(created.pane.mount.view?.state.kind).toBe('refused')
    })
    flushSync()
    return created
  }

  it('stays while its share list is open, however the path is spelled', async () => {
    const { pane, state } = await refused()
    state.path = 'smb://testnas/'
    flushSync()
    expect(pane.mount.view?.state.kind).toBe('refused')
  })

  it.each([
    ['the Servers list', 'network', 'smb://'],
    ['another server', 'network', 'smb://othernas'],
    ['a local folder', 'root', '/Users/test_user_1'],
  ])('is gone once the pane went to %s, and stays gone on the way back', async (_, volumeId, path) => {
    const { pane, state } = await refused()
    state.volumeId = volumeId
    state.path = path
    flushSync()
    expect(pane.mount.view).toBeNull()
    state.volumeId = 'network'
    state.path = 'smb://testnas'
    flushSync()
    expect(pane.mount.view).toBeNull()
  })

  it('shows nowhere when the answer comes only after the pane went to another server', async () => {
    let refuse!: (error: unknown) => void
    h.mountNetworkShare.mockReturnValue(
      new Promise((_, reject) => {
        refuse = reject
      }),
    )
    const { pane, state } = create()
    pane.openShare(shareRow('public'))
    flushSync()
    state.path = 'smb://othernas'
    flushSync()
    refuse(new MountFailure({ type: 'host_unreachable', server: 'testnas.local' }))
    await vi.waitFor(() => {
      expect(pane.mount.view?.state.kind).not.toBe('connecting')
    })
    flushSync()
    expect(pane.mount.view).toBeNull()
  })

  it('leaves the keyboard alone when the sign-in it asked for is cancelled after the pane left', async () => {
    let cancel!: () => void
    h.openSignInSheet.mockReturnValue(
      new Promise((resolve) => {
        cancel = () => {
          resolve({ kind: 'cancelled' })
        }
      }),
    )
    h.mountNetworkShare.mockRejectedValue(
      new MountFailure({ type: 'auth_required', server: 'testnas.local', share: 'public' }),
    )
    const { pane, state, focusSignIn } = create()
    pane.openShare(shareRow('public'))
    await vi.waitFor(() => {
      expect(pane.mount.signingIn).toBe(true)
    })
    state.volumeId = 'root'
    state.path = '/Users/test_user_1'
    flushSync()
    cancel()
    await vi.waitFor(() => {
      expect(pane.mount.signingIn).toBe(false)
    })
    expect(pane.mount.view).toBeNull()
    expect(pane.mount.handleKeyDown(new KeyboardEvent('keydown', { key: 'ArrowDown' }))).toBe(false)
    expect(focusSignIn).not.toHaveBeenCalled()
  })

  it('sends an account typed for one server to that server only', async () => {
    h.hosts = [
      testnas,
      { ...testnas, id: 'othernas-id', name: 'Othernas', hostname: 'othernas.local', ipAddress: undefined },
    ]
    let answer!: () => Promise<unknown>
    h.openSignInSheet.mockImplementation(
      (ask: { attempt: (typed: object) => Promise<unknown> }) =>
        new Promise(() => {
          answer = () =>
            ask.attempt({
              mode: 'sign-in',
              username: 'test_user_1',
              secret: { secret: 'secret', remember: false },
            })
        }),
    )
    h.mountNetworkShare.mockRejectedValue(
      new MountFailure({ type: 'auth_required', server: 'testnas.local', share: 'public' }),
    )
    const { pane, state } = create()
    pane.openShare(shareRow('public'))
    await vi.waitFor(() => {
      expect(pane.mount.signingIn).toBe(true)
    })
    state.path = 'smb://othernas'
    flushSync()
    await answer()
    expect(h.mountNetworkShare.mock.calls.map((call: unknown[]) => call[0])).toEqual(['192.168.50.10', '192.168.50.10'])
  })
})
