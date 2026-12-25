/**
 * The servers wrappers. Two risks live here and nowhere else in the family:
 * the argument order every command shares (`volumeId, attemptId, secret` reads
 * the same for a dial and a cancel), and `connectSavedPlace`'s typed refusal,
 * which is a `Result` on the wire and has to reach the caller as a throw rather
 * than as a `{ status: 'error' }` object nobody switches on.
 */

import { describe, it, expect, vi, beforeEach } from 'vitest'

vi.mock('#lib/ipc/bindings.js', () => ({
  commands: {
    listSavedServers: vi.fn(),
    connectSavedPlace: vi.fn(),
    connectServer: vi.fn(),
    cancelServerConnect: vi.fn(),
    disconnectPlace: vi.fn(),
    setPlacePinned: vi.fn(),
    setPlaceAutoReconnect: vi.fn(),
    forgetServer: vi.fn(),
    hasServerSecret: vi.fn(),
    forgetServerSecret: vi.fn(),
    updateSavedServer: vi.fn(),
    savedServerOfShareList: vi.fn(),
    shareListHost: vi.fn(),
    saveS3AccountRoot: vi.fn(),
    forgetSavedSmbHost: vi.fn(),
    forgetSavedSmbHostPassword: vi.fn(),
  },
}))

import { commands } from '#lib/ipc/bindings.js'
import {
  cancelServerConnect,
  connectSavedPlace,
  connectServer,
  disconnectPlace,
  forgetServer,
  forgetServerSecret,
  hasServerSecret,
  listSavedServers,
  newServerAttemptId,
  setPlaceAutoReconnect,
  setPlacePinned,
  updateSavedServer,
  savedServerOfShareList,
  shareListHost,
  saveS3AccountRoot,
  forgetSavedSmbHost,
  forgetSavedSmbHostPassword,
  type ServerTarget,
} from './servers'
import { KeychainFailure } from '#lib/servers/keychain-failure.js'

const target: ServerTarget = {
  protocol: 'sftp',
  displayName: 'Testnas',
  host: 'testnas.local',
  port: 22,
  username: 'test_user_1',
  remoteRoot: '/srv/data',
  startFolder: null,
  keyFile: null,
  useAgent: true,
  autoReconnect: true,
}

beforeEach(() => {
  vi.clearAllMocks()
})

describe('dialing', () => {
  it('hands a saved place its id, the caller’s attempt id, and the offer, in that order', async () => {
    vi.mocked(commands.connectSavedPlace).mockResolvedValueOnce({
      status: 'ok',
      data: { outcome: 'connected', volumeId: 'sftp-nas-local-22-test_user_1' },
    })
    const offer = { secret: 'hunter2', remember: false }
    const outcome = await connectSavedPlace('sftp-nas-local-22-test_user_1', 'attempt-1', offer)
    // No account beside the secret: only an SMB share's sheet has one to send.
    expect(commands.connectSavedPlace).toHaveBeenCalledWith(
      'sftp-nas-local-22-test_user_1',
      'attempt-1',
      offer,
      null,
      null,
    )
    expect(outcome).toEqual({ outcome: 'connected', volumeId: 'sftp-nas-local-22-test_user_1' })
  })

  it('offers no secret by default: the dial reads the store', async () => {
    vi.mocked(commands.connectSavedPlace).mockResolvedValueOnce({ status: 'ok', data: { outcome: 'timed_out' } })
    await connectSavedPlace('sftp-nas-local-22-test_user_1', 'attempt-2')
    expect(commands.connectSavedPlace).toHaveBeenCalledWith(
      'sftp-nas-local-22-test_user_1',
      'attempt-2',
      null,
      null,
      null,
    )
  })

  it('throws a saved-place refusal instead of handing back a result nobody switches on', async () => {
    // ❗ Neither refusal is something a person did: both mean the connect flow
    // picked the wrong move for the volume's standing, which is a bug to see in
    // a log, not a message to word for a user.
    vi.mocked(commands.connectSavedPlace).mockResolvedValueOnce({
      status: 'error',
      error: { reason: 'already_connected', volumeId: 'sftp-nas-local-22-test_user_1' },
    })
    await expect(connectSavedPlace('sftp-nas-local-22-test_user_1', 'attempt-3')).rejects.toThrow()
  })

  it('passes an add-mode target through whole', async () => {
    vi.mocked(commands.connectServer).mockResolvedValueOnce({ outcome: 'needs_credentials' })
    await connectServer(target, 'attempt-4')
    expect(commands.connectServer).toHaveBeenCalledWith(target, 'attempt-4', null, null)
  })

  it('mints a fresh attempt id every time', () => {
    expect(newServerAttemptId()).not.toBe(newServerAttemptId())
    expect(newServerAttemptId().startsWith('server-connect-')).toBe(true)
  })

  it('cancels by the same id the dial was given', async () => {
    vi.mocked(commands.cancelServerConnect).mockResolvedValueOnce(true)
    expect(await cancelServerConnect('attempt-1')).toBe(true)
    expect(commands.cancelServerConnect).toHaveBeenCalledWith('attempt-1')
  })
})

describe('the saved list', () => {
  it('reads it whole', async () => {
    vi.mocked(commands.listSavedServers).mockResolvedValueOnce([])
    expect(await listSavedServers()).toEqual([])
  })

  it('keeps the pin and the two forgets apart', async () => {
    vi.mocked(commands.setPlacePinned).mockResolvedValueOnce(true)
    vi.mocked(commands.forgetServer).mockResolvedValueOnce(true)
    vi.mocked(commands.forgetServerSecret).mockResolvedValueOnce(true)
    vi.mocked(commands.hasServerSecret).mockResolvedValueOnce(true)
    vi.mocked(commands.disconnectPlace).mockResolvedValueOnce(false)

    await setPlacePinned('sftp-nas-local-22-test_user_1', false)
    await forgetServer('sftp-nas-local-22-test_user_1')
    await forgetServerSecret('sftp-nas-local-22-test_user_1')
    expect(await hasServerSecret('sftp-nas-local-22-test_user_1')).toBe(true)
    // `false` is a disconnect racing a dropped session, not a problem.
    expect(await disconnectPlace('sftp-nas-local-22-test_user_1')).toBe(false)

    expect(commands.setPlacePinned).toHaveBeenCalledWith('sftp-nas-local-22-test_user_1', false)
    expect(commands.forgetServer).toHaveBeenCalledWith('sftp-nas-local-22-test_user_1')
    expect(commands.forgetServerSecret).toHaveBeenCalledWith('sftp-nas-local-22-test_user_1')
  })

  it('moves the "Reconnect automatically" switch alone, by place', async () => {
    vi.mocked(commands.setPlaceAutoReconnect).mockResolvedValueOnce(false)
    // `false` is a place nothing saved: a one-shot connection has nothing to persist.
    expect(await setPlaceAutoReconnect('sftp-nas-local-22-test_user_1', true)).toBe(false)
    expect(commands.setPlaceAutoReconnect).toHaveBeenCalledWith('sftp-nas-local-22-test_user_1', true)
  })

  it('edits a server through the same shape the add sheet collects', async () => {
    vi.mocked(commands.updateSavedServer).mockResolvedValueOnce({ outcome: 'start_folder_outside_root' })
    expect(await updateSavedServer(target, 'sftp-nas-local-22-test_user_1')).toEqual({
      outcome: 'start_folder_outside_root',
    })
    expect(commands.updateSavedServer).toHaveBeenCalledWith(target, 'sftp-nas-local-22-test_user_1')
  })
})

describe('the Servers list’s lookups', () => {
  it('reads the saved server a share list stands for by its path', async () => {
    vi.mocked(commands.savedServerOfShareList).mockResolvedValueOnce('manual-testnas-local-445')
    expect(await savedServerOfShareList('smb://testnas.local')).toBe('manual-testnas-local-445')
    expect(commands.savedServerOfShareList).toHaveBeenCalledWith('smb://testnas.local')
  })

  it('hands the share list’s host over in the frontend’s shape: an unknown IP is absent, ❌ not null', async () => {
    vi.mocked(commands.shareListHost).mockResolvedValueOnce({
      id: 'manual-TestNAS-local-445',
      name: 'TestNAS.local',
      hostname: 'TestNAS.local',
      ipAddress: null,
      port: 445,
      source: 'manual',
    })
    expect(await shareListHost('smb://testnas.local')).toEqual({
      id: 'manual-TestNAS-local-445',
      name: 'TestNAS.local',
      hostname: 'TestNAS.local',
      ipAddress: undefined,
      port: 445,
      source: 'manual',
    })
    vi.mocked(commands.shareListHost).mockResolvedValueOnce(null)
    expect(await shareListHost('smb://gone-nas')).toBeNull()
  })

  it('saves an S3 account’s root by the account’s own id', async () => {
    vi.mocked(commands.saveS3AccountRoot).mockResolvedValueOnce(true)
    expect(await saveS3AccountRoot('s3-account-1')).toBe(true)
    expect(commands.saveS3AccountRoot).toHaveBeenCalledWith('s3-account-1')
  })

  it('forgets an SMB host and its password by the row’s id, and throws a store’s refusal typed', async () => {
    vi.mocked(commands.forgetSavedSmbHost).mockResolvedValueOnce(true)
    expect(await forgetSavedSmbHost('testnas')).toBe(true)
    vi.mocked(commands.forgetSavedSmbHostPassword).mockResolvedValueOnce({ status: 'ok', data: false })
    expect(await forgetSavedSmbHostPassword('testnas')).toBe(false)
    vi.mocked(commands.forgetSavedSmbHostPassword).mockResolvedValueOnce({
      status: 'error',
      error: { type: 'access_denied', message: 'denied' },
    })
    await expect(forgetSavedSmbHostPassword('testnas')).rejects.toBeInstanceOf(KeychainFailure)
  })
})
