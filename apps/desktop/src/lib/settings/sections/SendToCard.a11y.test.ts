/**
 * Tier-3 a11y audit for the "Remembered apps" card (`SendToCard.svelte`), one case per state a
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
    status: { kind: 'found', path: '/Applications/VLC.app' },
    icon: 'data:image/webp;base64,AA',
    letter: null,
  },
  {
    app: {
      bundleId: 'com.example.gone',
      path: '/Applications/Gone.app',
      displayName: 'Gone',
    },
    status: { kind: 'notFound' },
    icon: null,
    letter: null,
  },
  {
    app: {
      bundleId: 'com.example.slow',
      path: '/Volumes/testdisk/Slow.app',
      displayName: 'Slow',
    },
    status: { kind: 'notCheckedYet' },
    icon: null,
    letter: null,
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
  ipc.sendToList.mockResolvedValue({ revision: 1, seq: 1, apps: APPS })
})

afterEach(() => {
  cleanup?.()
  cleanup = undefined
})

describe('SendToCard a11y', () => {
  it('with apps, one missing and one not checked yet, has no violations', async () => {
    await expectNoA11yViolations(await mountCard())
  })

  it('with no apps has no violations', async () => {
    ipc.sendToList.mockResolvedValue({ revision: 0, seq: 1, apps: [] })
    await expectNoA11yViolations(await mountCard())
  })
})
