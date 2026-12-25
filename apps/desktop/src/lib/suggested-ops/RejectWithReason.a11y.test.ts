/**
 * "Reject with reason…" (#1927): the field takes focus, ⌘⏎ or Reject sends what was typed, and
 * Escape drops it without saying no. Vitest runs as Linux, so the primary modifier is Ctrl.
 */

import { beforeEach, describe, expect, it, vi } from 'vitest'
import { flushSync, mount, tick, unmount } from 'svelte'
import { expectNoA11yViolations } from '#lib/test-a11y.js'

const { rejectGroup } = vi.hoisted(() => ({ rejectGroup: vi.fn() }))

vi.mock('./suggested-ops-trigger.svelte', () => ({ rejectGroup }))

const RejectWithReason = (await import('./RejectWithReason.svelte')).default

beforeEach(() => {
  document.body.innerHTML = ''
  rejectGroup.mockReset()
})

/** Mounts the button and opens its field, answering the field. */
async function openField(server = false): Promise<{ field: HTMLTextAreaElement; component: ReturnType<typeof mount> }> {
  const target = document.createElement('div')
  document.body.appendChild(target)
  const component = mount(RejectWithReason, { target, props: { groupId: 7, server, disabled: false } })
  flushSync()
  const button = target.querySelector<HTMLButtonElement>('button[aria-expanded]')
  if (!button) throw new Error('no Reject with reason button')
  button.click()
  flushSync()
  await tick()
  const field = document.querySelector<HTMLTextAreaElement>('.ui-popover textarea')
  if (!field) throw new Error('the reason field did not open')
  return { field, component }
}

function type(field: HTMLTextAreaElement, text: string): void {
  field.value = text
  field.dispatchEvent(new Event('input', { bubbles: true }))
  flushSync()
}

describe('Reject with reason', () => {
  it('opens a field that takes focus and caps the reason', async () => {
    const { field, component } = await openField()

    expect(document.activeElement).toBe(field)
    expect(field.maxLength).toBe(200)
    void unmount(component)
  })

  it('sends the typed reason on the primary modifier plus Return', async () => {
    const { field, component } = await openField()
    type(field, 'still seeding these')

    field.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', ctrlKey: true, bubbles: true }))
    flushSync()

    expect(rejectGroup).toHaveBeenCalledWith(7, 'still seeding these')
    expect(document.querySelector('.ui-popover')).toBeNull()
    void unmount(component)
  })

  it('keeps a plain Return as a new line', async () => {
    const { field, component } = await openField()

    field.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))
    flushSync()

    expect(rejectGroup).not.toHaveBeenCalled()
    void unmount(component)
  })

  it('sends it from the Reject button too', async () => {
    const { field, component } = await openField()
    type(field, 'keep the installers')

    const reject = [...document.querySelectorAll<HTMLButtonElement>('.ui-popover button')].find(
      (button) => button.textContent.trim() === 'Reject',
    )
    reject?.click()
    flushSync()

    expect(rejectGroup).toHaveBeenCalledWith(7, 'keep the installers')
    void unmount(component)
  })

  it('drops the field on Escape without saying no', async () => {
    const { field, component } = await openField()
    type(field, 'never mind')

    field.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
    flushSync()

    expect(rejectGroup).not.toHaveBeenCalled()
    expect(document.querySelector('.ui-popover')).toBeNull()
    void unmount(component)
  })

  it('shows a sample reason that fits the card', async () => {
    const files = await openField()
    expect(files.field.placeholder).toBe('For example: I’m still seeding these')
    void unmount(files.component)
    document.body.innerHTML = ''

    const server = await openField(true)
    expect(server.field.placeholder).toBe('For example: I add servers myself')
    await expectNoA11yViolations(document.body)
    void unmount(server.component)
  })

  // A plain word used as a password is one nobody can spot afterwards, so the person hears where
  // the text goes while typing it, sighted or not, on both kinds of card.
  it.each([false, true])(
    'says by the field that the reason is kept and goes to the AI (server: %s)',
    async (server) => {
      const { field, component } = await openField(server)

      const note = document.getElementById(field.getAttribute('aria-describedby') ?? '')
      expect(note?.textContent).toBe(
        'Cmdr adds your reason to its notes about you and sends them to your AI service with every message. Leave passwords out.',
      )
      expect(field.closest('.reason-form')?.contains(note)).toBe(true)
      void unmount(component)
    },
  )

  it('has no a11y violations while open', async () => {
    const { component } = await openField()

    await expectNoA11yViolations(document.body)
    void unmount(component)
  })
})
