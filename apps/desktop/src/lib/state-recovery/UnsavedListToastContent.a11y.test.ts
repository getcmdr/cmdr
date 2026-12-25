/**
 * Tier 3 a11y tests for `UnsavedListToastContent.svelte`: with "Try again" and without.
 */

import { describe, it, vi, beforeEach } from 'vitest'
import { mount, tick } from 'svelte'
import type { UnsavedList } from '#lib/ipc/bindings.js'
import { expectNoA11yViolations } from '#lib/test-a11y.js'

vi.mock('#lib/tauri-commands/index.js', () => ({ retryUnsavedList: () => Promise.resolve({ kind: 'saved' }) }))
vi.mock('#lib/ui/toast/index.js', () => ({ dismissToast: (): void => {}, addToast: (): void => {} }))

import UnsavedListToastContent from './UnsavedListToastContent.svelte'

const shapes: UnsavedList[] = [
  { list: 'smb_servers', reason: 'blocked', change: { kind: 'added', name: 'testnas.local' }, serial: 1 },
  { list: 'smb_shares', reason: 'not_loaded', change: { kind: 'other' }, serial: 2 },
]

beforeEach(() => {
  document.body.innerHTML = ''
})

describe('UnsavedListToastContent a11y', () => {
  for (const unsaved of shapes) {
    it(`${unsaved.reason} has no a11y violations`, async () => {
      const target = document.createElement('div')
      document.body.appendChild(target)
      mount(UnsavedListToastContent, { target, props: { toastId: 'toast-1', unsaved } })
      await tick()
      await expectNoA11yViolations(target)
    })
  }
})
