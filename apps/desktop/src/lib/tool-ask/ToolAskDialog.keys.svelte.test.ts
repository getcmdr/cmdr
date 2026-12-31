/**
 * An agent's question takes no reflex yes from the keyboard on any desktop: the dialog parks focus
 * on the scrim (no button has it, so Return presses nothing), and the first Tab lands on Decline,
 * even where the row shows Allow first (Windows, KDE), so Tab then Return declines.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushSync, mount, tick } from 'svelte'
import { withConventions } from '#lib/platform/test-platform.js'
import type { ConventionsDesktop } from '#lib/platform/index.js'
import { _resetForTests as resetFocusTraps } from '#lib/ui/focus-trap.js'
import { ARM_QUIET_MS } from '#lib/ui/started-elsewhere-guard.js'

vi.mock('#lib/tauri-commands/index.js', () => ({
  answerToolAsk: () => Promise.resolve(),
  notifyDialogOpened: vi.fn(),
  notifyDialogClosed: vi.fn(),
}))

import ToolAskHost from './ToolAskHost.svelte'
import { receiveToolAsk, receiveToolAskDismissed } from './tool-ask.svelte'

let undo: (() => void) | undefined

beforeEach(() => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'Date'] })
})

afterEach(() => {
  vi.useRealTimers()
  receiveToolAskDismissed('r1')
  flushSync()
  undo?.()
  undo = undefined
  resetFocusTraps()
  document.body.innerHTML = ''
})

async function openOn(desktop: ConventionsDesktop): Promise<HTMLElement> {
  undo = withConventions(desktop)
  const target = document.createElement('div')
  document.body.appendChild(target)
  mount(ToolAskHost, { target })
  receiveToolAsk({
    requestId: 'r1',
    startedBy: 'agent',
    facts: {
      kind: 'pathWrite',
      action: 'move',
      itemCount: 1,
      items: [{ name: 'proj', folder: '/Users/test_user_1/code', newName: null }],
      shownDestination: '/Users/test_user_1/Dropbox',
      destinationIsNew: false,
      resolvedDestination: null,
      destinationVolume: null,
      onClash: 'skip',
      cautions: [
        {
          why: 'holdsPrivateData',
          path: '/Users/test_user_1/code/proj',
          inside: '/Users/test_user_1/code/proj/.env',
          more: 0,
        },
      ],
      leavesBehind: null,
      foldersMerge: false,
      undo: 'yes',
    },
  })
  flushSync()
  await tick()
  await tick()
  // The question arms once the keyboard has been quiet; a Tab before that moves nothing.
  vi.advanceTimersByTime(ARM_QUIET_MS)
  await tick()
  return target
}

describe('an agent question from the keyboard', () => {
  for (const desktop of ['macos', 'windows', 'kde', 'gnome'] as ConventionsDesktop[]) {
    it(`${desktop}: no button has focus at first, and the first Tab lands on Decline`, async () => {
      const target = await openOn(desktop)
      const focused = (): string => (document.activeElement as HTMLElement | null)?.textContent.trim() ?? ''
      expect(target.querySelector('button:focus')).toBeNull()

      document.activeElement?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Tab', bubbles: true }))
      await tick()

      expect(focused()).toBe('Don’t allow')
    })
  }
})
