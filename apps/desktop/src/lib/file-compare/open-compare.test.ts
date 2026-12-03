/**
 * Tests for `open-compare.ts`: the URL carries both files and both volumes, percent-encoded,
 * and the window is a hidden, resizable `compare-*` window sized for two columns.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'

const { created } = vi.hoisted(() => ({ created: [] as { label: string; options: Record<string, unknown> }[] }))

vi.mock('@tauri-apps/api/dpi', () => ({ LogicalPosition: vi.fn() }))
vi.mock('@tauri-apps/api/webviewWindow', () => ({
  WebviewWindow: vi.fn(function (label: string, options: Record<string, unknown>) {
    created.push({ label, options })
  }),
}))
vi.mock('#lib/window-positioning.js', () => ({
  readMainRect: () => Promise.resolve(null),
  readMonitors: () => Promise.resolve([]),
  cascadeFromMain: vi.fn(),
  clampToMonitor: vi.fn(),
  nearestMonitor: vi.fn(),
}))
vi.mock('#lib/app-mode.js', () => ({
  decorateChildWindowTitle: (title: string) => title,
  isE2eRun: () => false,
  orderChildWindowToBackInE2e: vi.fn(),
}))
vi.mock('#lib/child-window-show.js', () => ({ scheduleShowFallback: vi.fn() }))
vi.mock('#lib/intl/messages.svelte.js', () => ({ getMessage: (key: string) => key }))

import { compareWindowUrl, openCompareWindow } from './open-compare'

const left = { path: '/test dir/a&b.txt', volumeId: 'root' }
const right = { path: '/test/c.txt', volumeId: 'vol 2' }

describe('compareWindowUrl', () => {
  it('encodes both paths and both volume ids', () => {
    expect(compareWindowUrl(left, right)).toBe(
      '/compare?left=%2Ftest%20dir%2Fa%26b.txt&leftVolume=root&right=%2Ftest%2Fc.txt&rightVolume=vol%202',
    )
  })

  it('round-trips through URLSearchParams', () => {
    const params = new URL(compareWindowUrl(left, right), 'http://localhost').searchParams
    expect(params.get('left')).toBe(left.path)
    expect(params.get('rightVolume')).toBe(right.volumeId)
  })
})

describe('openCompareWindow', () => {
  beforeEach(() => {
    created.length = 0
  })

  it('creates a hidden compare-* window at the compare URL', async () => {
    await openCompareWindow(left, right)

    expect(created).toHaveLength(1)
    expect(created[0].label).toMatch(/^compare-\d+$/)
    expect(created[0].options).toMatchObject({
      url: compareWindowUrl(left, right),
      title: 'compare.window.fallbackTitle',
      width: 1100,
      height: 700,
      resizable: true,
      visible: false,
      center: true,
    })
  })
})
