/**
 * Tier-3 tests for `SendToCard.svelte`, the "Remembered apps" card in Behavior › Opening files.
 *
 * The list lives in the backend, so what's pinned here is the list → rendering map (rows,
 * the empty state, a missing app), that a removal names the app, renders what the backend
 * answered, and is announced with focus moved on, that a double-click removes one app, that a
 * change made elsewhere (the Open with menu) lands live and an older answer never replaces it,
 * and that the card hides without the capability or under a search that misses it.
 *
 * The `#lib/tauri-commands` wrappers are mocked.
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { mount, tick, unmount } from 'svelte'
import { withCapabilities } from '#lib/platform/test-platform.js'
import type { RuleApp } from '#lib/tauri-commands/index.js'
import type { SendToList, SendToView } from '#lib/tauri-commands/index.js'
import { SendToRefused } from '#lib/tauri-commands/send-to.js'

const ipc = vi.hoisted(() => ({
  sendToList: vi.fn(),
  sendToRemove: vi.fn(),
  onSendToChanged: vi.fn(),
}))
vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('#lib/tauri-commands/index.js')>()),
  ...ipc,
}))

// Hoisted: the card's import graph reads the platform while modules load.
vi.hoisted(() => {
  vi.stubGlobal('__CMDR_PLATFORM__', 'macos')
  vi.stubGlobal('__CMDR_CAPABILITIES__', { openWithRules: true })
})

import { clearSearchIndex } from '#lib/settings/settings-search.js'
import SendToCard from './SendToCard.svelte'

const VLC: RuleApp = {
  bundleId: 'org.videolan.vlc',
  path: '/Applications/VLC.app',
  displayName: 'VLC',
}
const CODE: RuleApp = {
  bundleId: 'com.example.code',
  path: '/Applications/Code.app',
  displayName: 'Code',
}
const GONE: RuleApp = {
  bundleId: 'com.example.gone',
  path: '/Applications/Gone.app',
  displayName: 'Gone',
}

function view(app: RuleApp, found = true): SendToView {
  return {
    app,
    status: found ? { kind: 'found', path: app.path } : { kind: 'notFound' },
    icon: found ? 'data:image/webp;base64,AA' : null,
    letter: null,
  }
}

/** `app` as a lookup past its time shows it. */
function unchecked(app: RuleApp): SendToView {
  return { app, status: { kind: 'notCheckedYet' }, icon: null, letter: null }
}

/** The list as of `revision`, built `seq`th (by default, as many as the revision). */
function list(revision: number, apps: SendToView[], seq = revision): SendToList {
  return { revision, seq, apps }
}

let changed: ((list: SendToList) => void) | null = null
let mounted: { target: HTMLElement; instance: ReturnType<typeof mount> } | undefined

async function settle(): Promise<void> {
  for (let i = 0; i < 4; i++) await tick()
}

async function mountCard(searchQuery = ''): Promise<HTMLElement> {
  const target = document.createElement('div')
  document.body.appendChild(target)
  mounted = {
    target,
    instance: mount(SendToCard, { target, props: { searchQuery } }),
  }
  await settle()
  return target
}

function rowTexts(target: HTMLElement): string[] {
  return Array.from(target.querySelectorAll<HTMLElement>('.send-to-text')).map((el) =>
    el.textContent.replace(/\s+/g, ' ').trim(),
  )
}

function removeButtons(target: HTMLElement): HTMLButtonElement[] {
  return Array.from(target.querySelectorAll<HTMLButtonElement>('.send-to-actions button'))
}

function announced(): string {
  return document.querySelector('[data-live-announcer]')?.textContent ?? ''
}

beforeEach(() => {
  vi.clearAllMocks()
  clearSearchIndex()
  withCapabilities('openWithRules')
  changed = null
  ipc.sendToList.mockResolvedValue(list(1, [view(VLC), view(CODE)]))
  ipc.onSendToChanged.mockImplementation((onChange: (list: SendToList) => void) => {
    changed = onChange
    return Promise.resolve(() => {})
  })
})

afterEach(() => {
  if (mounted) {
    void unmount(mounted.instance)
    mounted.target.remove()
    mounted = undefined
  }
  document.body.innerHTML = ''
})

describe('the app list', () => {
  it('shows each app with its icon and a Remove, with no Add button', async () => {
    const target = await mountCard()

    expect(rowTexts(target)).toEqual(['VLC', 'Code'])
    expect(target.querySelectorAll('.send-to-icon img')).toHaveLength(2)
    expect(removeButtons(target).map((b) => b.textContent.trim())).toEqual(['Remove', 'Remove'])
    expect(removeButtons(target)[0].getAttribute('aria-describedby')).toBe('send-to-app-0')
    expect(target.querySelector('.send-to-empty')).toBeNull()
    // The third is the menu's own key in the intro.
    expect(target.querySelectorAll('button:not(.shortcut-chip)')).toHaveLength(2)
  })

  it('shows the letter an app has in the Open with menu', async () => {
    ipc.sendToList.mockResolvedValue(list(1, [{ ...view(VLC), letter: 'V' }, view(CODE)]))
    const target = await mountCard()
    const rows = [...target.querySelectorAll('.send-to-row')]
    expect(rows.map((row) => row.querySelector('kbd, .shortcut-chip')?.textContent.trim())).toEqual(['V', undefined])
  })

  it('says how apps get here when there are none', async () => {
    ipc.sendToList.mockResolvedValue(list(0, []))
    const target = await mountCard()

    expect(target.querySelector('.send-to-empty')?.textContent).toBe(
      'No apps yet. Open a folder with an app, or pick one with Open with → Other…, and it shows here.',
    )
    expect(target.querySelector('.send-to-list')).toBeNull()
  })

  it('marks an app that is gone and falls back to a generic glyph', async () => {
    ipc.sendToList.mockResolvedValue(list(1, [view(GONE, false)]))
    const target = await mountCard()

    expect(target.querySelector('.send-to-missing')?.textContent.trim()).toBe('Gone isn’t installed')
    expect(target.querySelector('.send-to-icon img')).toBeNull()
    expect(target.querySelector('.send-to-icon svg, .send-to-icon .icon')).not.toBeNull()
  })

  it('follows a change made elsewhere, like the Open with menu', async () => {
    ipc.sendToList.mockResolvedValue(list(0, []))
    const target = await mountCard()
    expect(target.querySelector('.send-to-empty')).not.toBeNull()

    changed?.(list(1, [view(CODE), view(VLC)]))
    await settle()

    expect(rowTexts(target)).toEqual(['Code', 'VLC'])
    expect(target.querySelector('.send-to-empty')).toBeNull()
  })

  it('keeps a newer event over an older answer that lands after it', async () => {
    let resolveList: (answer: SendToList) => void = () => {}
    ipc.sendToList.mockReturnValue(new Promise<SendToList>((r) => (resolveList = r)))
    const target = await mountCard()
    changed?.(list(2, [view(CODE)]))
    resolveList(list(1, [view(VLC)]))
    await settle()

    expect(rowTexts(target)).toEqual(['Code'])
  })

  it('says it couldn’t check an app in time, without calling it uninstalled', async () => {
    ipc.sendToList.mockResolvedValue(list(1, [unchecked(VLC)]))
    const target = await mountCard()

    expect(target.querySelector('.send-to-missing')?.textContent.trim()).toBe(
      'Cmdr couldn’t check on VLC in time. Its disk may not be responding.',
    )
    expect(rowTexts(target).join(' ')).not.toContain('isn’t installed')
  })

  it('corrects “not checked yet” when the late lookup’s list arrives at the same revision', async () => {
    ipc.sendToList.mockResolvedValue(list(1, [unchecked(VLC)], 5))
    const target = await mountCard()

    changed?.(list(1, [view(VLC)], 6))
    await settle()
    expect(target.querySelector('.send-to-missing')).toBeNull()

    changed?.(list(1, [unchecked(VLC)], 4))
    await settle()
    expect(target.querySelector('.send-to-missing')).toBeNull()
  })

  it('listens before it reads, so a change in between isn’t lost', async () => {
    const order: string[] = []
    ipc.onSendToChanged.mockImplementation((onChange: (list: SendToList) => void) => {
      order.push('listen')
      changed = onChange
      return Promise.resolve(() => {})
    })
    ipc.sendToList.mockImplementation(() => {
      order.push('read')
      return Promise.resolve(list(1, [view(VLC)]))
    })
    await mountCard()

    expect(order).toEqual(['listen', 'read'])
  })

  it('shows the empty state, and logs, when the list can’t be read', async () => {
    ipc.sendToList.mockRejectedValue(new Error('test: backend unavailable'))
    const target = await mountCard()

    expect(target.querySelector('.send-to-empty')).not.toBeNull()
  })
})

describe('removing an app', () => {
  it('shows the backend’s list, announces it, and lands on the Remove now in that slot', async () => {
    ipc.sendToRemove.mockResolvedValue(list(2, [view(CODE)]))
    const target = await mountCard()

    removeButtons(target)[0].click()
    await settle()

    expect(ipc.sendToRemove).toHaveBeenCalledExactlyOnceWith(VLC)
    expect(rowTexts(target)).toEqual(['Code'])
    await vi.waitFor(() => {
      expect(announced()).toBe('Removed VLC from remembered apps.')
    })
    expect(document.activeElement).toBe(removeButtons(target)[0])
  })

  it('lands on the card heading when the last app goes', async () => {
    ipc.sendToList.mockResolvedValue(list(1, [view(VLC)]))
    ipc.sendToRemove.mockResolvedValue(list(2, []))
    const target = await mountCard()

    removeButtons(target)[0].click()
    await settle()

    expect(target.querySelector('.send-to-empty')).not.toBeNull()
    const heading = document.activeElement as HTMLElement
    expect(heading.textContent.trim()).toBe('Remembered apps')
    expect(heading.getAttribute('tabindex')).toBe('-1')
    heading.blur()
    expect(heading.hasAttribute('tabindex')).toBe(false)
  })

  it('removes one app on a double-click, holding the Remove until the answer lands', async () => {
    let resolveRemove: (answer: SendToList) => void = () => {}
    ipc.sendToRemove.mockReturnValue(new Promise<SendToList>((r) => (resolveRemove = r)))
    const target = await mountCard()

    const first = removeButtons(target)[0]
    first.click()
    await settle()
    expect(first.getAttribute('aria-disabled')).toBe('true')
    first.click()
    await settle()
    resolveRemove(list(2, [view(CODE)]))
    await settle()

    expect(ipc.sendToRemove).toHaveBeenCalledExactlyOnceWith(VLC)
    expect(rowTexts(target)).toEqual(['Code'])
  })

  it('does nothing visible when the app was already removed elsewhere', async () => {
    ipc.sendToRemove.mockRejectedValue(new SendToRefused({ kind: 'notListed' }))
    const target = await mountCard()

    removeButtons(target)[1].click()
    await settle()

    expect(rowTexts(target)).toEqual(['VLC', 'Code'])
    expect(announced()).toBe('')
  })
})

describe('visibility', () => {
  it('renders nothing where the OS has no Open with', async () => {
    withCapabilities()
    const target = await mountCard()

    expect(target.querySelector('section')).toBeNull()
    expect(ipc.sendToList).not.toHaveBeenCalled()
  })

  it('hides under a search that doesn’t reach it, and shows under one that does', async () => {
    const hidden = await mountCard('zoom')
    expect(hidden.querySelector('section')).toBeNull()
    clearSearchIndex()
    const shown = await mountCard('send to')
    expect(shown.querySelector('section#settings-send-to')).not.toBeNull()
  })
})
