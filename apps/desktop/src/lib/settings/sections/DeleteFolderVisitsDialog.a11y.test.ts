/**
 * Tier 3 a11y tests for `DeleteFolderVisitsDialog.svelte`, plus the one behaviour the
 * component owns: once the delete is in flight, nothing can cancel it or fire a
 * second one.
 */

import { describe, expect, it, onTestFinished, vi } from 'vitest'
import { withConventions } from '#lib/platform/test-platform.js'
import { mount, tick } from 'svelte'
import { computeAccessibleDescription } from 'dom-accessibility-api'
import DeleteFolderVisitsDialog from './DeleteFolderVisitsDialog.svelte'
import { expectNoA11yViolations } from '#lib/test-a11y.js'

vi.mock('#lib/tauri-commands/index.js', () => ({
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
}))

interface Handlers {
  onConfirm: ReturnType<typeof vi.fn>
  onCancel: ReturnType<typeof vi.fn>
}

async function mountDialog(isDeleting: boolean): Promise<{ target: HTMLElement } & Handlers> {
  const target = document.createElement('div')
  document.body.appendChild(target)
  const onConfirm = vi.fn()
  const onCancel = vi.fn()
  mount(DeleteFolderVisitsDialog, { target, props: { isDeleting, onConfirm, onCancel } })
  await tick()
  return { target, onConfirm, onCancel }
}

describe('DeleteFolderVisitsDialog a11y', () => {
  it('idle has no a11y violations', async () => {
    const { target } = await mountDialog(false)
    await expectNoA11yViolations(target)
    target.remove()
  })

  it('deleting has no a11y violations', async () => {
    const { target } = await mountDialog(true)
    await expectNoA11yViolations(target)
    target.remove()
  })
})

describe('DeleteFolderVisitsDialog behaviour', () => {
  it('is an alertdialog reporting the delete-folder-visits id', async () => {
    const { target } = await mountDialog(false)
    expect(target.querySelector('[role="alertdialog"]')).not.toBeNull()
    const { notifyDialogOpened } = await import('#lib/tauri-commands/index.js')
    expect(vi.mocked(notifyDialogOpened).mock.calls.map(([id]) => id)).toContain('delete-folder-visits')
    target.remove()
  })

  // An alertdialog's reader opens on its title and description: without the description,
  // VoiceOver asks the question and never says what goes and what stays.
  it('describes itself with what goes and what stays', async () => {
    const { target } = await mountDialog(false)
    const dialog = target.querySelector('[role="alertdialog"]')
    expect(dialog).not.toBeNull()
    const message = target.querySelector('.confirm-message')?.textContent.trim() ?? ''
    expect(message).not.toBe('')
    expect(computeAccessibleDescription(dialog as Element)).toBe(message)
    target.remove()
  })

  it('confirms on Enter while idle', async () => {
    const { target, onConfirm } = await mountDialog(false)
    target
      .querySelector('[role="alertdialog"]')
      ?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))
    await tick()
    expect(onConfirm).toHaveBeenCalledTimes(1)
    target.remove()
  })

  it('ignores Enter while deleting, so a delete in flight can’t be re-fired', async () => {
    const { target, onConfirm } = await mountDialog(true)
    target
      .querySelector('[role="alertdialog"]')
      ?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))
    await tick()
    expect(onConfirm).not.toHaveBeenCalled()
    target.remove()
  })

  // Delete is the danger default: Return confirms from anywhere but another footer button.
  it.each(['macos', 'windows', 'gnome'] as const)(
    'on %s, Return on Cancel never deletes instead, and the default reads as Enter',
    async (desktop) => {
      onTestFinished(withConventions(desktop))
      const { target, onConfirm } = await mountDialog(false)
      const [cancel, confirm] = [...target.querySelectorAll<HTMLButtonElement>('.modal-footer button')]
      expect(confirm.hasAttribute('data-dialog-default')).toBe(true)
      expect(confirm.getAttribute('aria-keyshortcuts')?.split(' ')).toContain('Enter')
      cancel.focus()
      cancel.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))
      await tick()
      expect(onConfirm).not.toHaveBeenCalled()
      target.remove()
    },
  )

  it('disables both buttons while deleting', async () => {
    const { target } = await mountDialog(true)
    const buttons = [...target.querySelectorAll('button')].filter((b) => !b.className.includes('close'))
    expect(buttons.length).toBeGreaterThan(0)
    expect(buttons.every((b) => b.disabled)).toBe(true)
    target.remove()
  })
})
