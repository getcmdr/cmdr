import { beforeEach, describe, expect, it, vi } from 'vitest'

const { listen, warn } = vi.hoisted(() => ({ listen: vi.fn(), warn: vi.fn() }))
vi.mock('#lib/ipc/bindings.js', () => ({
  commands: { drainPendingSettingsLink: vi.fn() },
  events: { openSettingsLink: { listen } },
}))
vi.mock('#lib/logging/logger.js', () => ({
  getAppLogger: () => ({ warn, debug: vi.fn(), info: vi.fn(), error: vi.fn() }),
}))

import { commands } from '#lib/ipc/bindings.js'
import { drainPendingSettingsLink, onOpenSettingsLink } from './settings-link'

beforeEach(() => {
  vi.clearAllMocks()
})

describe('drainPendingSettingsLink', () => {
  it('tells the backend this window is listening', async () => {
    vi.mocked(commands.drainPendingSettingsLink).mockResolvedValueOnce(undefined)
    await drainPendingSettingsLink()
    expect(commands.drainPendingSettingsLink).toHaveBeenCalledOnce()
    expect(warn).not.toHaveBeenCalled()
  })

  it('logs a failure rather than stopping window startup', async () => {
    vi.mocked(commands.drainPendingSettingsLink).mockRejectedValueOnce(new Error('IPC down'))
    await expect(drainPendingSettingsLink()).resolves.toBeUndefined()
    expect(warn).toHaveBeenCalledOnce()
  })
})

describe('onOpenSettingsLink', () => {
  it('hands the payload through', async () => {
    const handler = vi.fn()
    await onOpenSettingsLink(handler)
    const deliver = listen.mock.calls[0][0] as (event: { payload: unknown }) => void
    deliver({ payload: { settingId: 'a.b' } })
    expect(handler).toHaveBeenCalledExactlyOnceWith({ settingId: 'a.b' })
  })
})
