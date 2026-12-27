import { describe, it, expect, vi, beforeEach } from 'vitest'
import type { NfsMountSource } from '#lib/ipc/bindings.js'
import { formFromPrefill } from '#lib/servers/server-form.js'

const openAddServerSheet = vi.hoisted(() => vi.fn())
vi.mock('#lib/servers/open-sign-in.js', () => ({ openAddServerSheet }))
const savedNfsPlaceForMount = vi.hoisted(() => vi.fn())
vi.mock('#lib/tauri-commands/index.js', () => ({ savedNfsPlaceForMount }))

import { connectThroughServers, nfsAddressOf } from './nfs-mount-refusal'

const server: NfsMountSource = { host: 'testnas.local', export: '/share/Public' }

function makeDeps() {
  return {
    showServersList: vi.fn(),
    openSavedPlace: vi.fn(() => Promise.resolve(true)),
    openPlace: vi.fn(),
    openSmbHandOff: vi.fn(),
    selectAddedServer: vi.fn(() => true),
  }
}

beforeEach(() => {
  openAddServerSheet.mockReset()
  openAddServerSheet.mockResolvedValue({ kind: 'cancelled' })
  savedNfsPlaceForMount.mockReset()
  savedNfsPlaceForMount.mockResolvedValue(null)
})

describe('nfsAddressOf', () => {
  it('spells the mount’s server and export as an address the NFS add form reads whole', () => {
    const form = formFromPrefill(nfsAddressOf(server))
    expect(form.protocol).toBe('nfs')
    expect(form.address).toBe('nfs://testnas.local/share/Public')
    expect(form.nfs.exportPath).toBe('/share/Public')
  })

  it('brackets an IPv6 host, the way a URL spells one', () => {
    expect(nfsAddressOf({ host: 'fe80::1', export: '/share' })).toBe('nfs://[fe80::1]/share')
  })
})

describe('connectThroughServers', () => {
  it('takes the pane to the Servers list and opens the NFS add sheet on that server', async () => {
    const deps = makeDeps()
    await connectThroughServers(deps, server)
    expect(deps.showServersList).toHaveBeenCalledOnce()
    expect(openAddServerSheet).toHaveBeenCalledOnce()
    expect(openAddServerSheet.mock.calls[0][0]).toMatchObject({
      prefill: 'nfs://testnas.local/share/Public',
      protocol: 'nfs',
    })
  })

  it('lands where the sheet ends: the connected place, the added row, or an SMB hand-off', async () => {
    const deps = makeDeps()
    await connectThroughServers(deps, server)
    const options = openAddServerSheet.mock.calls[0][0] as {
      onConnected: (place: { volumeId: string; root: string }) => void
      onAdded: (added: { serverId: string; name: string }) => void
      onSmbHandOff: (handOff: unknown) => void
    }
    options.onConnected({ volumeId: 'nfs-1', root: 'nfs://testnas.local:2049/share%2FPublic' })
    expect(deps.openPlace).toHaveBeenCalledWith({ volumeId: 'nfs-1', root: 'nfs://testnas.local:2049/share%2FPublic' })
    options.onAdded({ serverId: 'server-1', name: 'testnas' })
    expect(deps.selectAddedServer).toHaveBeenCalledWith('server-1')
    const handOff = { host: { name: 'testnas' }, sharePath: null }
    options.onSmbHandOff(handOff)
    expect(deps.openSmbHandOff).toHaveBeenCalledWith(handOff)
  })

  it('never rejects when the sheet breaks down, leaving the pane on the Servers list', async () => {
    openAddServerSheet.mockRejectedValue(new Error('sheet broke'))
    const deps = makeDeps()
    await expect(connectThroughServers(deps, server)).resolves.toBeUndefined()
    expect(deps.showServersList).toHaveBeenCalledOnce()
  })

  it('shows the Servers list alone when the mount table named no server', async () => {
    const deps = makeDeps()
    await connectThroughServers(deps, null)
    expect(deps.showServersList).toHaveBeenCalledOnce()
    expect(openAddServerSheet).not.toHaveBeenCalled()
  })

  it('opens the saved place the mount comes from, with no Servers list and no add sheet', async () => {
    savedNfsPlaceForMount.mockResolvedValue('nfs-saved-1')
    const deps = makeDeps()
    await connectThroughServers(deps, server)
    expect(savedNfsPlaceForMount).toHaveBeenCalledWith(server)
    expect(deps.openSavedPlace).toHaveBeenCalledWith('nfs-saved-1')
    expect(deps.showServersList).not.toHaveBeenCalled()
    expect(openAddServerSheet).not.toHaveBeenCalled()
  })

  it('opens the add sheet as before when nothing saved matches the mount', async () => {
    const deps = makeDeps()
    await connectThroughServers(deps, server)
    expect(deps.openSavedPlace).not.toHaveBeenCalled()
    expect(deps.showServersList).toHaveBeenCalledOnce()
    expect(openAddServerSheet).toHaveBeenCalledOnce()
  })

  it('falls back to the add sheet when the saved place can’t be opened (it left the volume list)', async () => {
    savedNfsPlaceForMount.mockResolvedValue('nfs-saved-1')
    const deps = makeDeps()
    deps.openSavedPlace.mockResolvedValue(false)
    await connectThroughServers(deps, server)
    expect(deps.showServersList).toHaveBeenCalledOnce()
    expect(openAddServerSheet).toHaveBeenCalledOnce()
  })

  it('falls back to the add sheet when the saved-place lookup breaks down', async () => {
    savedNfsPlaceForMount.mockRejectedValue(new Error('ipc broke'))
    const deps = makeDeps()
    await expect(connectThroughServers(deps, server)).resolves.toBeUndefined()
    expect(deps.openSavedPlace).not.toHaveBeenCalled()
    expect(openAddServerSheet).toHaveBeenCalledOnce()
  })

  it('asks for no saved place when the mount table named no server', async () => {
    const deps = makeDeps()
    await connectThroughServers(deps, null)
    expect(savedNfsPlaceForMount).not.toHaveBeenCalled()
    expect(deps.showServersList).toHaveBeenCalledOnce()
  })
})

describe('a place whose server was removed', () => {
  it('opens the add sheet over the Servers list, filled in from the place’s own path', async () => {
    const deps = makeDeps()
    await connectThroughServers(deps, { address: 'sftp://test_user_1@testnas.local:22/srv' })
    expect(deps.showServersList).toHaveBeenCalledOnce()
    expect(savedNfsPlaceForMount).not.toHaveBeenCalled()
    expect(openAddServerSheet.mock.calls[0][0]).toMatchObject({ prefill: 'sftp://test_user_1@testnas.local:22/srv' })
  })

  it('opens it empty when the path names no server', async () => {
    await connectThroughServers(makeDeps(), { address: null })
    expect((openAddServerSheet.mock.calls[0][0] as { prefill?: string }).prefill).toBeUndefined()
  })
})
