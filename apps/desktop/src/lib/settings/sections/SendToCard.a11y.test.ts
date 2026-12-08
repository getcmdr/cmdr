/**
 * Tier-3 a11y audit for the "Send to" card (`SendToCard.svelte`), one case per state a
 * person can reach: apps (one with its app gone) and no apps.
 */

import { describe, it, vi, beforeEach, afterEach } from 'vitest'
import { mount, tick, unmount } from 'svelte'
import { expectNoA11yViolations } from '#lib/test-a11y.js'
import { withCapabilities } from '#lib/platform/test-platform.js'
import type { SendToView } from '#lib/tauri-commands/index.js'

const ipc = vi.hoisted(() => ({
  sendToList: vi.fn(),
  sendToRemove: vi.fn(),
  onSendToChanged: vi.fn(() => Promise.resolve(() => {})),
}))
vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('#lib/tauri-commands/index.js')>()),
  ...ipc,
}))

vi.hoisted(() => {
  vi.stubGlobal('__CMDR_PLATFORM__', 'macos')
  vi.stubGlobal('__CMDR_CAPABILITIES__', { openWithRules: true })
})

import SendToCard from './SendToCard.svelte'

const APPS: SendToView[] = [
  {
    app: {
      bundleId: 'org.videolan.vlc',
      path: '/Applications/VLC.app',
      displayName: 'VLC',
    },
    resolvedPath: '/Applications/VLC.app',
    icon: 'data:image/webp;base64,AA',
  },
  {
    app: {
      bundleId: 'com.example.gone',
      path: '/Applications/Gone.app',
      displayName: 'Gone',
    },
    resolvedPath: null,
    icon: null,
  },
]

let cleanup: (() => void) | undefined

async function mountCard(): Promise<HTMLElement> {
  const target = document.createElement('div')
  document.body.appendChild(target)
  const instance = mount(SendToCard, { target, props: { searchQuery: '' } })
  cleanup = () => {
    void unmount(instance)
    target.remove()
  }
  for (let i = 0; i < 4; i++) await tick()
  return target
}

beforeEach(() => {
  vi.clearAllMocks()
  withCapabilities('openWithRules')
  ipc.sendToList.mockResolvedValue({ revision: 1, apps: APPS })
})

afterEach(() => {
  cleanup?.()
  cleanup = undefined
})

describe('SendToCard a11y', () => {
  it('with apps, one of them missing, has no violations', async () => {
    await expectNoA11yViolations(await mountCard())
  })

  it('with no apps has no violations', async () => {
    ipc.sendToList.mockResolvedValue({ revision: 0, apps: [] })
    await expectNoA11yViolations(await mountCard())
  })
})
