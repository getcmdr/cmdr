/**
 * Tier 3 a11y tests for `BackgroundCloseDialog.svelte`, the one-time note the first time the
 * main window closes in background mode.
 */

import { describe, it, vi } from 'vitest'
import { mount, tick } from 'svelte'
import { expectNoA11yViolations } from '#lib/test-a11y.js'
import BackgroundCloseDialog from './BackgroundCloseDialog.svelte'

vi.mock('#lib/tauri-commands/index.js', () => ({
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
}))

describe('BackgroundCloseDialog a11y', () => {
  it('has no a11y violations', async () => {
    const target = document.createElement('div')
    document.body.appendChild(target)
    mount(BackgroundCloseDialog, { target, props: { onKeepRunning: () => {}, onQuit: () => {} } })
    await tick()
    await expectNoA11yViolations(target)
  })
})
