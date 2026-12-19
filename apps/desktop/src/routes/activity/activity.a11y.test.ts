/**
 * Tier 3 a11y tests for the AI activity window, mounted as the real page over a stubbed
 * `getActivityPage`: the empty state, a list holding one entry of each kind with the named gap
 * above it, and the refused-read state. Only the Tauri edges are stubbed.
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { mount, unmount, flushSync } from 'svelte'
import type { ActivityPage } from '#lib/ipc/bindings.js'
import { expectNoA11yViolations } from '#lib/test-a11y.js'
import { oneOfEach } from '#lib/activity/activity-test-fixtures.js'

const { resolved, noUnlisten, pages } = vi.hoisted(() => ({
  resolved: () => Promise.resolve(),
  noUnlisten: () => Promise.resolve(() => {}),
  pages: { next: null as ActivityPage | Error | null },
}))

vi.mock('#lib/tauri-commands/index.js', () => ({
  getActivityPage: vi.fn(() => {
    const page = pages.next
    if (page instanceof Error) return Promise.reject(page)
    return Promise.resolve(page ?? { entries: [], next: null, unavailable: [] })
  }),
  onActivityChanged: vi.fn(noUnlisten),
}))

vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ setFocus: vi.fn(), close: vi.fn() }) }))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(noUnlisten) }))
vi.mock('#lib/settings/window-settings.js', () => ({
  initWindowSettings: vi.fn(resolved),
  initWindowLanguageSync: vi.fn(() => () => {}),
}))
vi.mock('#lib/accent-color.js', () => ({ initAccentColor: vi.fn(resolved), cleanupAccentColor: vi.fn() }))
vi.mock('#lib/glass-material.js', () => ({ initGlassMaterial: vi.fn(resolved), cleanupGlassMaterial: vi.fn() }))
vi.mock('#lib/display-accessibility.js', () => ({
  initDisplayAccessibility: vi.fn(resolved),
  cleanupDisplayAccessibility: vi.fn(),
}))
vi.mock('#lib/text-size.svelte.js', () => ({ initTextSize: vi.fn(resolved), cleanupTextSize: vi.fn() }))
vi.mock('#lib/window-positioning.js', () => ({ trackOwnRect: vi.fn(noUnlisten) }))
vi.mock('#lib/child-window-show.js', () => ({ showSelfWindow: vi.fn() }))
vi.mock('#lib/child-window-close.js', () => ({ closeSelfWindow: vi.fn(() => Promise.resolve()) }))
vi.mock('#lib/settings/reactive-settings.svelte.js', () => ({
  formatDateTime: (seconds: number) => new Date(seconds * 1000).toISOString().slice(0, 16).replace('T', ' '),
}))
// The opener pulls in the Tauri window API; the page only needs its label.
vi.mock('#lib/activity/activity-window.js', () => ({ ACTIVITY_WINDOW_LABEL: 'activity' }))

import ActivityPageView from './+page.svelte'

let target: HTMLElement
let instance: ReturnType<typeof mount> | undefined

async function renderPage(page: ActivityPage | Error | null, ready: string): Promise<void> {
  pages.next = page
  target = document.createElement('div')
  document.body.appendChild(target)
  instance = mount(ActivityPageView, { target })
  await vi.waitFor(() => {
    flushSync()
    expect(target.querySelector(ready)).not.toBeNull()
  })
}

beforeEach(() => {
  document.body.innerHTML = ''
  instance = undefined
})

afterEach(() => {
  if (instance) void unmount(instance)
})

describe('AI activity window a11y', () => {
  it('empty state has no a11y violations', async () => {
    await renderPage(null, '.window-empty-state')
    await expectNoA11yViolations(target)
  })

  it('a list of every kind, with a named gap and more to load, has no a11y violations', async () => {
    const entries = oneOfEach()
    await renderPage({ entries, next: entries[entries.length - 1].key, unavailable: ['security'] }, '.activity-list')
    expect(target.querySelectorAll('.activity-list > li')).toHaveLength(entries.length)
    expect(target.querySelector('.gap')?.textContent).toContain('the security log')
    await expectNoA11yViolations(target)
  })

  it('a refused read says so, with a retry, and has no a11y violations', async () => {
    await renderPage(new Error('test refusal'), '.window-empty-state')
    expect(target.querySelector('.window-empty-state button')).not.toBeNull()
    await expectNoA11yViolations(target)
  })
})
