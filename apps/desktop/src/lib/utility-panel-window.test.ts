/**
 * The shared utility-panel opener, through both of its windows: the operation queue and the AI
 * activity window. A window the OS refuses to create has to leave a log line.
 *
 * `new WebviewWindow(...)` doesn't throw on a refusal; it emits `tauri://error` afterwards, so a
 * surface that never listens for it fails silently.
 */

import { describe, it, expect, vi, beforeEach } from 'vitest'

const { getByLabel, once, warn, emitTo, webviewWindow, raiseChildWindow, scheduleShowFallback, setWindowMaterial } =
  vi.hoisted(() => ({
    getByLabel: vi.fn<(label: string) => Promise<unknown>>(),
    scheduleShowFallback: vi.fn<(label: string) => void>(),
    raiseChildWindow: vi.fn<(label: string) => Promise<void>>(() => Promise.resolve()),
    once: vi.fn<(event: string, handler: (event: { payload: unknown }) => void) => Promise<() => void>>(),
    warn: vi.fn(),
    emitTo: vi.fn<(...args: unknown[]) => Promise<void>>(() => Promise.resolve()),
    webviewWindow: vi.fn<(label: string, options: { focus?: boolean; visible?: boolean }) => void>(),
    setWindowMaterial: vi.fn<(label: string, opaque: boolean, fill: string | null) => Promise<void>>(() =>
      Promise.resolve(),
    ),
  }))

vi.mock('@tauri-apps/api/webviewWindow', () => ({
  WebviewWindow: Object.assign(
    vi.fn(function constructWebviewWindow(label: string, options: { focus?: boolean }) {
      webviewWindow(label, options)
      return { once, setEffects: vi.fn(() => Promise.resolve()) }
    }),
    { getByLabel },
  ),
}))
vi.mock('@tauri-apps/api/dpi', () => ({ LogicalPosition: vi.fn() }))
vi.mock('@tauri-apps/api/event', () => ({ emitTo }))
vi.mock('@tauri-apps/api/window', () => ({ Effect: {}, EffectState: {} }))
// Reduce transparency on, so the only `once` the opener registers is the one under test.
vi.mock('#lib/tauri-commands/index.js', () => ({
  getShouldReduceTransparency: () => Promise.resolve(true),
  raiseChildWindow,
  setWindowMaterial,
}))
vi.mock('#lib/logging/logger.js', () => ({
  getAppLogger: () => ({ warn, info: vi.fn(), debug: vi.fn(), error: vi.fn() }),
}))
vi.mock('#lib/intl/messages.svelte.js', () => ({ tString: (key: string) => key }))
vi.mock('#lib/text-size.svelte.js', () => ({ getEffectiveScale: () => 1 }))
vi.mock('#lib/app-mode.js', () => ({
  decorateChildWindowTitle: (title: string) => title,
  isE2eRun: () => false,
  orderChildWindowToBackInE2e: () => Promise.resolve(),
}))
vi.mock('#lib/window-positioning.js', () => ({
  readMainRect: () => Promise.resolve(null),
  readMonitors: () => Promise.resolve([]),
  readSavedRect: () => Promise.resolve(null),
  resolveChildPosition: vi.fn(),
}))
vi.mock('#lib/child-window-show.js', () => ({ scheduleShowFallback }))

import { openQueueWindow } from './file-operations/queue/queue-window'
import { openActivityWindow } from './activity/activity-window'

beforeEach(() => {
  vi.clearAllMocks()
  getByLabel.mockResolvedValue(null)
  once.mockResolvedValue(() => {})
})

const windows = [
  { label: 'queue', url: '/queue', titleKey: 'queue.windowTitle', open: openQueueWindow },
  { label: 'activity', url: '/activity', titleKey: 'activity.windowTitle', open: openActivityWindow },
]

describe.each(windows)('the $label window', ({ label, url, titleKey, open }) => {
  it('creates the window at its route and title, hidden, for its page to slide in, with a fallback show', async () => {
    await open()

    expect(webviewWindow).toHaveBeenCalledWith(label, expect.objectContaining({ url, title: titleKey, visible: false }))
    expect(scheduleShowFallback).toHaveBeenCalledWith(label)
  })

  it('logs a window the OS refused to create, rather than failing silently', async () => {
    await open()

    const onError = once.mock.calls.find(([event]) => event === 'tauri://error')?.[1]
    expect(onError).toBeDefined()
    onError?.({ payload: `a webview with label \`${label}\` already exists` })
    expect(warn).toHaveBeenCalledTimes(1)
  })

  /**
   * Every opener is a person asking to look (a menu command, the corner chip, a toast's "Show
   * in operation queue"), so the window takes focus.
   */
  it('focuses a newly created window', async () => {
    await open()

    expect(webviewWindow).toHaveBeenCalledWith(label, expect.objectContaining({ focus: true }))
  })

  it('tells Rust it opened opaque (Reduce transparency is on), so Rust owns its fill from here', async () => {
    await open()

    expect(setWindowMaterial).toHaveBeenCalledWith(label, true, null)
  })

  // Regression anchor (ERR-APXNK): a minimized queue window ignored the old `focus-self` event,
  // because `setFocus()` is a no-op on a minimized or hidden window, so every later click on the
  // corner chip silently did nothing.
  it('has the backend raise an already-open window, minimized or not', async () => {
    getByLabel.mockResolvedValue({})

    await open()

    expect(raiseChildWindow).toHaveBeenCalledExactlyOnceWith(label)
    expect(emitTo).not.toHaveBeenCalled()
    expect(webviewWindow).not.toHaveBeenCalled()
  })

  it('logs a raise the backend refused, rather than failing silently', async () => {
    getByLabel.mockResolvedValue({})
    raiseChildWindow.mockRejectedValueOnce(new Error('no main thread'))

    await open()

    expect(warn).toHaveBeenCalledTimes(1)
  })
})
