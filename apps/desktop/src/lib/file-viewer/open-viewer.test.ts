/**
 * The viewer window's first title, set before its page is up: the file's name as a person reads it.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest'

const { created, registerStepOrigin } = vi.hoisted(() => ({
  created: [] as { label: string; options: Record<string, unknown> }[],
  registerStepOrigin: vi.fn((..._args: unknown[]) => Promise.resolve()),
}))

vi.mock('#lib/tauri-commands/index.js', () => ({
  viewerRegisterStepOrigin: registerStepOrigin,
  setWindowMaterial: () => Promise.resolve(),
}))

vi.mock('@tauri-apps/api/dpi', () => ({ LogicalPosition: vi.fn() }))
vi.mock('@tauri-apps/api/webviewWindow', () => ({
  WebviewWindow: vi.fn(function (label: string, options: Record<string, unknown>) {
    created.push({ label, options })
    return { once: vi.fn() }
  }),
}))
vi.mock('#lib/window-positioning.js', () => ({
  countOpenViewers: () => Promise.resolve(0),
  readMainRect: () => Promise.resolve(null),
  readMonitors: () => Promise.resolve([]),
  readSavedRect: () => Promise.resolve(null),
  resolveViewerRect: () => null,
}))
vi.mock('#lib/app-mode.js', () => ({
  decorateChildWindowTitle: (title: string) => title,
  isE2eRun: () => false,
  orderChildWindowToBackInE2e: vi.fn(),
}))
vi.mock('#lib/child-window-show.js', () => ({ scheduleShowFallback: vi.fn() }))
vi.mock('#lib/intl/messages.svelte.js', () => ({ getMessage: (key: string) => key }))

import { openFileViewer } from './open-viewer'

describe('openFileViewer', () => {
  beforeEach(() => {
    created.length = 0
    registerStepOrigin.mockClear()
  })

  it("shows a name's bytes that aren't text the way the pane does, and opens the file by its own name", async () => {
    // `caf\xE9.txt` on an SFTP server: the byte travels as one private-use escape.
    const path = 'sftp://test_user_1@testnas.local/caf\u{10FEE9}.txt'

    await openFileViewer(path, 'sftp-testnas')

    expect(created).toHaveLength(1)
    expect(created[0].options.title).toBe('caf\uFFFD.txt')
    expect(created[0].options.url).toContain(encodeURIComponent(path))
  })

  it('says which listing it opens from before the window exists, so the window can ask', async () => {
    registerStepOrigin.mockImplementationOnce(() => {
      expect(created).toHaveLength(0)
      return Promise.resolve()
    })

    await openFileViewer('/photos/a.jpg', 'root', { stepOrigin: { listingId: 'lst-1', name: 'a.jpg' } })

    expect(registerStepOrigin).toHaveBeenCalledExactlyOnceWith(created[0].label, 'lst-1', 'a.jpg', null)
  })

  it('passes on the selected files to step through', async () => {
    const stepOrigin = { listingId: 'lst-1', name: 'a.jpg', among: ['a.jpg', 'c.jpg'] }
    await openFileViewer('/photos/a.jpg', 'root', { stepOrigin })

    expect(registerStepOrigin).toHaveBeenCalledWith(created[0].label, 'lst-1', 'a.jpg', ['a.jpg', 'c.jpg'])
  })

  it('opens the file even when it can’t say where from, and says nothing for one with no listing', async () => {
    registerStepOrigin.mockRejectedValueOnce(new Error('gone'))
    await openFileViewer('/photos/a.jpg', 'root', { stepOrigin: { listingId: 'lst-1', name: 'a.jpg' } })
    await openFileViewer('/logs/app.log')

    expect(created).toHaveLength(2)
    expect(registerStepOrigin).toHaveBeenCalledOnce()
  })
})
