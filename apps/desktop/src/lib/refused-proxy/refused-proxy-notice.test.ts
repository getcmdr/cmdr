/**
 * How a proxy setting Cmdr can't use reaches the person (#2340): the main window takes the launch's one
 * notice at start or on the nudge, and says where the proxy is set and what to do.
 */

import { beforeEach, describe, expect, it, onTestFinished, vi } from 'vitest'
import type { RefusedProxySource } from '#lib/ipc/bindings.js'
import { withPlatform } from '#lib/platform/test-platform.js'

const { addToast, takeRefusedProxy } = vi.hoisted(() => ({
  addToast: vi.fn(),
  takeRefusedProxy: vi.fn<() => Promise<RefusedProxySource | null>>(),
}))
vi.mock('#lib/ui/toast/index.js', () => ({ addToast }))

const unlisten = vi.fn()
let nudge: (() => void) | null = null
vi.mock('#lib/tauri-commands/index.js', () => ({
  takeRefusedProxy,
  onRefusedProxyQueued: (callback: () => void) => {
    nudge = callback
    return Promise.resolve(unlisten)
  },
}))

import {
  REFUSED_PROXY_TOAST_ID,
  refusedProxyMessage,
  startRefusedProxyNotice,
  stopRefusedProxyNotice,
} from './refused-proxy-notice'

const httpsProxy: RefusedProxySource = { kind: 'variable', name: 'HTTPS_PROXY' }

beforeEach(() => {
  stopRefusedProxyNotice()
  vi.clearAllMocks()
  nudge = null
})

describe('refusedProxyMessage', () => {
  it('names each variable, and asks for the restart a variable needs', () => {
    for (const name of ['HTTPS_PROXY', 'https_proxy', 'HTTP_PROXY', 'http_proxy', 'ALL_PROXY', 'all_proxy']) {
      expect(refusedProxyMessage({ kind: 'variable', name })).toBe(
        `Cmdr didn’t connect, because it can’t use the proxy address in the ${name} environment variable. Cloud AI, updates, and WebDAV or S3 servers may not work until you fix or remove that variable and restart Cmdr.`,
      )
    }
  })

  it('names the settings on each system, with no restart to ask for', () => {
    const places = {
      macos: 'System Settings > Network',
      windows: 'Settings > Network & internet',
      linux: 'your system’s network settings',
    } as const
    for (const platform of ['macos', 'windows', 'linux'] as const) {
      const restore = withPlatform(platform)
      try {
        expect(refusedProxyMessage({ kind: 'systemSettings' }), platform).toBe(
          `Cmdr didn’t connect, because it can’t use the proxy set in ${places[platform]}. Cloud AI, updates, and WebDAV or S3 servers may not work until you fix or remove that proxy.`,
        )
      } finally {
        restore()
      }
    }
  })
})

describe('startRefusedProxyNotice', () => {
  it('shows what launch ran into before the window listened, and keeps it up', async () => {
    onTestFinished(withPlatform('macos'))
    takeRefusedProxy.mockResolvedValueOnce(httpsProxy)
    await startRefusedProxyNotice()
    expect(addToast).toHaveBeenCalledExactlyOnceWith(refusedProxyMessage(httpsProxy), {
      id: REFUSED_PROXY_TOAST_ID,
      level: 'warn',
      dismissal: 'persistent',
    })
  })

  it('shows one that comes later, once, on the nudge', async () => {
    takeRefusedProxy
      .mockResolvedValueOnce(null)
      .mockResolvedValueOnce({ kind: 'systemSettings' })
      .mockResolvedValue(null)
    await startRefusedProxyNotice()
    expect(addToast).not.toHaveBeenCalled()
    nudge?.()
    nudge?.()
    await vi.waitFor(() => {
      expect(takeRefusedProxy).toHaveBeenCalledTimes(3)
      expect(addToast).toHaveBeenCalledOnce()
    })
  })

  it('stays quiet when the question itself goes unanswered', async () => {
    takeRefusedProxy.mockRejectedValueOnce(new Error('IPC down'))
    await startRefusedProxyNotice()
    expect(addToast).not.toHaveBeenCalled()
  })

  it('stops listening with the window', async () => {
    takeRefusedProxy.mockResolvedValue(null)
    await startRefusedProxyNotice()
    stopRefusedProxyNotice()
    expect(unlisten).toHaveBeenCalledOnce()
  })
})
