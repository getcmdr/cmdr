/**
 * The offer a switched-off share makes: whichever switch is off goes on, and the backend has both
 * before the caller opens the share again.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({
  settingOn: false,
  allowSmbDirectConnection: vi.fn(() => Promise.resolve(null)),
  setDirectSmbConnection: vi.fn(() => Promise.resolve(null)),
  setSetting: vi.fn(),
}))

vi.mock('#lib/tauri-commands/index.js', () => ({
  allowSmbDirectConnection: h.allowSmbDirectConnection,
  setDirectSmbConnection: h.setDirectSmbConnection,
}))
vi.mock('#lib/settings/index.js', () => ({ getSetting: () => h.settingOn, setSetting: h.setSetting }))

import { allowDirectConnection } from './allow-direct-connection'

const SHARE = { server: '192.168.50.10', share: 'media' }

describe('allowDirectConnection', () => {
  beforeEach(() => {
    vi.clearAllMocks()
  })

  it('turns the setting on too, since either switch alone keeps the share shut', async () => {
    h.settingOn = false
    await allowDirectConnection(SHARE)
    expect(h.allowSmbDirectConnection).toHaveBeenCalledWith('192.168.50.10', 'media')
    expect(h.setSetting).toHaveBeenCalledWith('network.directSmbConnection', true)
    expect(h.setDirectSmbConnection).toHaveBeenCalledWith(true)
  })

  it('leaves a setting that is on alone', async () => {
    h.settingOn = true
    await allowDirectConnection(SHARE)
    expect(h.allowSmbDirectConnection).toHaveBeenCalledWith('192.168.50.10', 'media')
    expect(h.setSetting).not.toHaveBeenCalled()
    expect(h.setDirectSmbConnection).not.toHaveBeenCalled()
  })
})
