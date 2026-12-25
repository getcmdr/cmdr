/**
 * What an SFTP sign-in sends to the backend: the pick, the cancel, and another account.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { clearIpcMocks, installIpcMock, type IpcRecorder } from '#lib/ipc/test-helpers.js'

vi.mock('#lib/stores/volume-store.svelte.js', () => ({ getVolumes: () => [] }))

import { openSignInForPlace } from './open-sign-in'
import { closeSignInSheet, currentSignInRequest } from './sign-in-sheet-state.svelte'
import type { SignInSheetRequest, SignInSubmission } from './sign-in-contract'
import type { SignInShape } from '#lib/ipc/bindings.js'

const VOLUME_ID = 'sftp-nas-local-22-test_user_1'
const OTHER_ID = 'sftp-nas-local-22-test_user_2'
const KEYS_ONLY: SignInShape = { kind: 'ssh', ask: 'keys', passwordAccepted: false }

function saved(volumeId: string, username: string) {
  const appRoot = `sftp://${username}@testnas.local:22/`
  return {
    id: volumeId,
    protocol: 'sftp',
    displayName: 'Testnas',
    address: 'testnas.local:22',
    username,
    pinned: true,
    lastConnectedAt: null,
    places: [{ volumeId, name: 'Testnas', pinned: true, connected: false, appRoot }],
  }
}

let ipc: IpcRecorder

beforeEach(() => {
  ipc = installIpcMock()
  ipc.mock('list_saved_servers', () => [saved(VOLUME_ID, 'test_user_1'), saved(OTHER_ID, 'test_user_2')])
  ipc.mock('get_volume_sign_in_state', () => ({ kind: 'password' }))
  ipc.mock('has_server_secret', () => false)
  ipc.mock('cancel_server_connect', () => true)
})
afterEach(() => {
  closeSignInSheet({ kind: 'cancelled' })
  clearIpcMocks()
})

async function sheetIn(mode: 'sign-in' | 'add'): Promise<Exclude<SignInSheetRequest, { mode: 'edit' }>> {
  for (let i = 0; i < 20; i++) {
    const request = currentSignInRequest()
    if (request?.mode === mode) return request
    await new Promise((resolve) => setTimeout(resolve, 0))
  }
  throw new Error(`no ${mode} sheet was opened`)
}

const pickingTheAgent: SignInSubmission = { mode: 'sign-in', secret: null, username: null, ssh: { kind: 'agent' } }

describe('a place that isn’t connected', () => {
  it('opens on what its own dial learned, ❌ not on the backend’s password fallback', async () => {
    void openSignInForPlace({
      volumeId: VOLUME_ID,
      registered: false,
      firstOutcome: { outcome: 'needs_ssh_sign_in', shape: KEYS_ONLY, reason: 'nothing_offered' },
    })
    expect(await sheetIn('sign-in')).toMatchObject({ shape: KEYS_ONLY, refusal: 'ssh_keys_only' })
    expect(ipc.callCount('get_volume_sign_in_state')).toBe(0)
  })

  it('dials with the pick, and hands the sheet the new shape', async () => {
    const passphrase: SignInShape = { kind: 'ssh', ask: 'key_passphrase', passwordAccepted: false }
    ipc.mock('connect_saved_place', () => ({
      outcome: 'needs_ssh_sign_in',
      shape: passphrase,
      reason: 'key_passphrase_needed',
    }))
    void openSignInForPlace({ volumeId: VOLUME_ID, registered: false })
    const request = await sheetIn('sign-in')

    const outcome = await request.attempt(pickingTheAgent, new AbortController().signal)
    expect(ipc.lastCall('connect_saved_place')?.payload).toMatchObject({ secret: null, ssh: { kind: 'agent' } })
    expect(outcome).toEqual({ kind: 'refused', refusal: 'key_passphrase_needed', shape: passphrase })
  })

  /** ❗ A dial left running would connect and SAVE what the person just cancelled. */
  it('calls its dial off when the sheet closes on it', async () => {
    ipc.mock('connect_saved_place', () => ({ outcome: 'cancelled' }))
    void openSignInForPlace({ volumeId: VOLUME_ID, registered: false })
    const request = await sheetIn('sign-in')

    const closing = new AbortController()
    const round = request.attempt(pickingTheAgent, closing.signal)
    closing.abort()
    await round
    const dialed = ipc.lastCall('connect_saved_place')?.payload as { attemptId: string }
    expect(ipc.lastCall('cancel_server_connect')?.payload).toEqual({ attemptId: dialed.attemptId })
  })
})

describe('a registered volume', () => {
  it('signs back in through its own volume, ❌ never a dial, and retries only a refused save', async () => {
    ipc.mock('get_volume_sign_in_state', () => KEYS_ONLY)
    ipc.mock('sign_in_to_sftp_volume', () => ({
      outcome: { outcome: 'connected', volumeId: VOLUME_ID },
      rememberRefused: true,
    }))
    ipc.mock('remember_volume_sign_in', () => ({ rememberRefused: false }))
    void openSignInForPlace({ volumeId: VOLUME_ID, registered: true })
    const request = await sheetIn('sign-in')
    expect(request).toMatchObject({ shape: KEYS_ONLY })

    const withPassphrase: SignInSubmission = {
      mode: 'sign-in',
      secret: { secret: 'letmein', remember: true },
      username: null,
      ssh: { kind: 'key_file', path: '/keys/id_ed25519' },
    }
    const { signal } = new AbortController()
    expect(await request.attempt(withPassphrase, signal)).toMatchObject({ kind: 'connected', rememberRefused: true })
    expect(ipc.lastCall('sign_in_to_sftp_volume')?.payload).toMatchObject({
      volumeId: VOLUME_ID,
      ssh: { kind: 'key_file', path: '/keys/id_ed25519' },
      secret: { secret: 'letmein', remember: true },
    })
    expect(await request.attempt(withPassphrase, signal)).toEqual({ kind: 'connected', volumeId: VOLUME_ID })
    expect(ipc.callCount('sign_in_to_sftp_volume')).toBe(1)
    expect(ipc.callCount('remember_volume_sign_in')).toBe(1)
    expect(ipc.callCount('connect_saved_place')).toBe(0)
  })
})

describe('another account', () => {
  it('opens the add sheet at the same address with no account, and answers with the place it added', async () => {
    const seam = openSignInForPlace({ volumeId: VOLUME_ID, registered: false })
    await sheetIn('sign-in')
    closeSignInSheet({ kind: 'different_account' })

    expect(await sheetIn('add')).toMatchObject({ prefill: 'sftp://testnas.local:22' })
    closeSignInSheet({ kind: 'connected', volumeId: OTHER_ID })
    expect(await seam).toEqual({
      signedIn: false,
      instead: { volumeId: OTHER_ID, root: 'sftp://test_user_2@testnas.local:22/' },
    })
    expect(ipc.callCount('forget_server')).toBe(0)
    expect(ipc.callCount('update_saved_server')).toBe(0)
  })
})
