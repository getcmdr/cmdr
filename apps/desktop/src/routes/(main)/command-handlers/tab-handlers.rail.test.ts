/**
 * ⌘W closes what has focus: with the Ask Cmdr rail focused, `tab.close` closes the rail and
 * leaves the pane's tabs (and the window) alone (#1931).
 *
 * Two roads carry ⌘W here, and both end in the `tab.close` handler: the native menu's
 * accelerator (`execute-command tab.close`, no DOM keydown) and, off macOS, the document
 * keydown resolver. The resolver half is pinned below with focus in a textarea, the
 * composer's shape; the handler half covers both roads, since it doesn't know which one ran it.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'

const m = vi.hoisted(() => ({ closeRail: vi.fn<() => void>() }))
vi.mock('#lib/ask-cmdr/ask-cmdr-trigger.svelte.js', () => ({ closeRail: m.closeRail }))
const windowClose = vi.hoisted(() => vi.fn(() => Promise.resolve()))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ close: windowClose }) }))

import { tabHandlers } from './tab-handlers'
import type { CommandHandlerContext } from './types'
import { explorerState } from '#lib/file-explorer/pane/explorer-state.svelte.js'
import { resolveGlobalKeyAction } from '../global-keydown'
import { initShortcutDispatch, destroyShortcutDispatch } from '#lib/shortcuts/shortcut-dispatch.js'
import { withPlatform } from '#lib/platform/test-platform.js'

function runTabClose(closeResult: 'closed' | 'last-tab') {
  const closeActiveTabWithConfirmation = vi.fn(() => Promise.resolve(closeResult))
  const hctx = {
    explorerRef: { closeActiveTabWithConfirmation },
    ctx: {},
    dispatchArgs: undefined,
  } as unknown as CommandHandlerContext
  const done = (tabHandlers['tab.close'] as (h: CommandHandlerContext) => Promise<void>)(hctx)
  return { done, closeActiveTabWithConfirmation }
}

describe('tab.close with the Ask Cmdr rail focused', () => {
  beforeEach(() => {
    vi.clearAllMocks()
  })
  afterEach(() => {
    explorerState.setRailFocused(false)
  })

  it('closes the rail, not the tab', async () => {
    explorerState.setRailFocused(true)
    const { done, closeActiveTabWithConfirmation } = runTabClose('closed')
    await done
    expect(m.closeRail).toHaveBeenCalledOnce()
    expect(closeActiveTabWithConfirmation).not.toHaveBeenCalled()
  })

  it('never closes the window, even when the pane has one tab', async () => {
    explorerState.setRailFocused(true)
    const { done } = runTabClose('last-tab')
    await done
    expect(windowClose).not.toHaveBeenCalled()
  })

  it('closes the tab as before when the rail does not have focus', async () => {
    const { done, closeActiveTabWithConfirmation } = runTabClose('closed')
    await done
    expect(closeActiveTabWithConfirmation).toHaveBeenCalledOnce()
    expect(m.closeRail).not.toHaveBeenCalled()
  })
})

describe('the keydown road reaches tab.close from the composer', () => {
  it.each(['linux', 'windows'] as const)('Ctrl+W in a focused textarea dispatches tab.close on %s', (platform) => {
    withPlatform(platform)
    initShortcutDispatch()
    const textarea = document.createElement('textarea')
    document.body.appendChild(textarea)
    textarea.focus()
    try {
      const event = new KeyboardEvent('keydown', { key: 'w', code: 'KeyW', ctrlKey: true })
      expect(resolveGlobalKeyAction(event, { dialogOpen: false, paletteOpen: false })).toEqual({
        kind: 'dispatch',
        commandId: 'tab.close',
      })
    } finally {
      textarea.remove()
      destroyShortcutDispatch()
    }
  })
})
