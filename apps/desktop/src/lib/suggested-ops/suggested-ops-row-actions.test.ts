/**
 * The AI suggestions list's row actions (#1929): which key means which action, through the
 * shortcuts system so rebinds apply, and what each does with the row's file. A file that's gone
 * opens nothing and says so.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import { withPlatform } from '#lib/platform/test-platform.js'

const m = vi.hoisted(() => ({
  missing: false,
  close: vi.fn(),
  view: vi.fn(() => Promise.resolve()),
  edit: vi.fn(() => Promise.resolve('opened')),
  openApp: vi.fn(() => Promise.resolve('opened')),
  toast: vi.fn(),
}))
vi.mock('./suggested-ops-trigger.svelte', () => ({
  closeSuggestedOps: m.close,
  isOpMissing: () => m.missing,
}))
vi.mock('#lib/file-viewer/open-viewer.js', () => ({ openFileViewer: m.view }))
vi.mock('#lib/file-explorer/pane/opening/editor-open.js', () => ({ openInEditorOrExplain: m.edit }))
vi.mock('#lib/file-explorer/pane/opening/default-app-open.js', () => ({ openWithDefaultAppOrExplain: m.openApp }))
vi.mock('#lib/ui/toast/index.js', () => ({ addToast: m.toast }))

import { rowActionForKey, runRowAction } from './suggested-ops-row-actions'
import type { SuggestedGroupView, SuggestedOpView } from '#lib/tauri-commands/index.js'

withPlatform('macos')

const group = { groupId: 4, sourceVolumeId: 'root' } as SuggestedGroupView
const op = { opId: 9, sourcePath: '/Users/test_user_1/Downloads/report.pdf' } as SuggestedOpView
const key = (init: KeyboardEventInit) => new KeyboardEvent('keydown', init)

describe('rowActionForKey', () => {
  it('reads the panes’ keys', () => {
    expect(rowActionForKey(key({ key: 'Enter', code: 'Enter' }))).toBe('reveal')
    expect(rowActionForKey(key({ key: 'F3', code: 'F3' }))).toBe('view')
    expect(rowActionForKey(key({ key: 'F4', code: 'F4' }))).toBe('edit')
    expect(rowActionForKey(key({ key: 'Enter', code: 'Enter', shiftKey: true }))).toBe('openInApp')
    expect(rowActionForKey(key({ key: ' ', code: 'Space' }))).toBe('toggle')
  })

  it('leaves every other key alone', () => {
    expect(rowActionForKey(key({ key: 'F5', code: 'F5' }))).toBeNull()
    expect(rowActionForKey(key({ key: 'a', code: 'KeyA' }))).toBeNull()
  })
})

describe('runRowAction', () => {
  const revealPath = vi.fn(() => Promise.resolve())

  beforeEach(() => {
    vi.clearAllMocks()
    m.missing = false
  })

  it('reveal closes the dialog, then shows the file in a pane', async () => {
    await runRowAction('reveal', { group, op, revealPath })
    expect(m.close).toHaveBeenCalledOnce()
    expect(revealPath).toHaveBeenCalledWith({ path: op.sourcePath, kind: 'file' })
  })

  it('view, edit, and open in app act on the row’s file, on its volume', async () => {
    await runRowAction('view', { group, op, revealPath })
    expect(m.view).toHaveBeenCalledWith(op.sourcePath, 'root')
    await runRowAction('edit', { group, op, revealPath })
    expect(m.edit).toHaveBeenCalledWith('root', op.sourcePath)
    await runRowAction('openInApp', { group, op, revealPath })
    expect(m.openApp).toHaveBeenCalledWith('root', { path: op.sourcePath, name: 'report.pdf', isDirectory: false })
    expect(m.close).not.toHaveBeenCalled()
  })

  it('a gone file opens nothing and says it’s gone', async () => {
    m.missing = true
    for (const action of ['reveal', 'view', 'edit', 'openInApp'] as const) {
      await runRowAction(action, { group, op, revealPath })
    }
    expect(m.close).not.toHaveBeenCalled()
    expect(revealPath).not.toHaveBeenCalled()
    expect(m.view).not.toHaveBeenCalled()
    expect(m.edit).not.toHaveBeenCalled()
    expect(m.openApp).not.toHaveBeenCalled()
    expect(m.toast).toHaveBeenCalledTimes(4)
    expect(m.toast).toHaveBeenCalledWith(expect.stringContaining('report.pdf'), { level: 'info' })
  })
})
