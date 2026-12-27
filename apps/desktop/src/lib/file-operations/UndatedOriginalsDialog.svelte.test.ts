/**
 * The rendered "Delete the originals?" (#2552): ❗ Return never deletes, on any desktop, and Escape and ×
 * keep them. The host's decisions have their own tests (`undated-originals.svelte.test.ts`).
 */

import { afterEach, describe, expect, it, onTestFinished, vi } from 'vitest'
import { flushSync, mount, tick, unmount } from 'svelte'

vi.mock('#lib/tauri-commands/index.js', async (original) => ({
  ...(await original<Record<string, unknown>>()),
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
}))

import { ALL_CONVENTION_DESKTOPS, pressReturnOnFooterButtons } from '#lib/ui/test-return-safety.js'
import { withConventions } from '#lib/platform/test-platform.js'
import UndatedOriginalsDialog from './UndatedOriginalsDialog.svelte'
import { buttonLabel } from './test-button-label'

let component: ReturnType<typeof mount> | null = null

function render(count = 3, answering = false) {
  const answers = { onKeep: vi.fn(), onDelete: vi.fn(), onDismiss: vi.fn() }
  const target = document.createElement('div')
  document.body.appendChild(target)
  const question = { operationId: 'op-1', count, folderName: 'DCIM', severalFolders: false }
  component = mount(UndatedOriginalsDialog, { target, props: { question, answering, ...answers } })
  flushSync()
  return { ...answers, target }
}

function button(label: string): HTMLButtonElement {
  const found = [...document.querySelectorAll('button')].find((each) => buttonLabel(each) === label)
  if (!found) throw new Error(`no "${label}" button`)
  return found
}

function tickTheBox(): void {
  const box = document.querySelector<HTMLElement>('input[type="checkbox"]')
  if (!box) throw new Error('no checkbox')
  box.click()
  flushSync()
}

function press(key: string, on: EventTarget): void {
  on.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true }))
}

afterEach(() => {
  if (component) void unmount(component)
  component = null
  document.body.innerHTML = ''
})

describe('UndatedOriginalsDialog', () => {
  it('says how many there are, where, why, and that deleting is permanent', () => {
    render()
    const text = document.body.textContent
    expect(text).toContain('3 originals are still in “DCIM”.')
    expect(text).toContain('This device gives no dates for its files')
    expect(text).toContain('Deleting them is permanent.')
    expect(text).toContain('You can change this later in Settings.')
  })

  it('hands on each button’s answer with what the box says', () => {
    const { onKeep, onDelete } = render()
    button('Keep them').click()
    expect(onKeep).toHaveBeenCalledWith(false)
    tickTheBox()
    button('Delete them').click()
    expect(onDelete).toHaveBeenCalledWith(true)
  })

  it.each(ALL_CONVENTION_DESKTOPS)('never deletes on Return on %s', async (desktop) => {
    onTestFinished(withConventions(desktop))
    vi.useFakeTimers({ toFake: ['setTimeout', 'Date', 'performance'] })
    onTestFinished(() => void vi.useRealTimers())
    const { onDelete, target } = render()
    await tick()
    // Past the moment a dialog that opened by itself lets the keyboard through.
    vi.advanceTimersByTime(10_000)

    const overlay = document.querySelector('[role="dialog"]')?.parentElement ?? target
    press('Enter', overlay)
    press('Enter', button('Keep them'))
    expect(pressReturnOnFooterButtons(target, () => false)).toBeGreaterThan(1)
    await tick()

    expect(onDelete).not.toHaveBeenCalled()
    expect(button('Delete them').hasAttribute('data-dialog-default')).toBe(false)
    expect(button('Keep them').hasAttribute('data-dialog-default')).toBe(true)
    expect(document.activeElement).not.toBe(button('Delete them'))
  })

  it('takes Escape as closing, whatever the box says', async () => {
    const { onKeep, onDelete, onDismiss, target } = render()
    await tick()
    tickTheBox()
    press('Escape', document.querySelector('[role="dialog"]') ?? target)
    expect(onDismiss).toHaveBeenCalledTimes(1)
    expect(onKeep).not.toHaveBeenCalled()
    expect(onDelete).not.toHaveBeenCalled()
  })

  it('takes no second answer while one is on its way', () => {
    const { onDelete } = render(1, true)
    button('Delete them').click()
    expect(onDelete).not.toHaveBeenCalled()
  })
})
