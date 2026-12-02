/**
 * Where a once-ever toast's "You'll only see this once." lands (`toast-once-note.svelte.ts`):
 * above the action row when the toast has one, under the body when it doesn't, exactly once,
 * and nowhere on an ordinary toast.
 */

import { describe, it, expect, vi, afterEach } from 'vitest'
import { mount, tick, unmount } from 'svelte'
import ToastItem from './ToastItem.svelte'
import { tString } from '#lib/intl/messages.svelte.js'

const reportFlow = vi.hoisted(() => ({ openErrorReportFor: vi.fn() }))
vi.mock('#lib/error-reporter/error-report-flow.svelte.js', () => reportFlow)

const mounted: ReturnType<typeof mount>[] = []

async function mountItem(props: Record<string, unknown>): Promise<HTMLElement> {
  const target = document.createElement('div')
  document.body.appendChild(target)
  mounted.push(
    mount(ToastItem, {
      target,
      props: {
        id: 't1',
        content: 'Hello',
        level: 'info',
        dismissal: 'persistent',
        timeoutMs: 0,
        postedAt: Date.now(),
        onTimeout: vi.fn(),
        onUserDismiss: vi.fn(),
        ...props,
      },
    }),
  )
  await tick()
  return target
}

afterEach(() => {
  for (const item of mounted.splice(0)) void unmount(item)
  document.body.innerHTML = ''
})

const REPORT = { kind: 'message', from: 'errorToast', text: 'Hello' } as const

describe('the once note', () => {
  it('stays off an ordinary toast', async () => {
    const target = await mountItem({ report: REPORT })
    expect(target.querySelector('[data-toast-once-note]')).toBeNull()
  })

  it('sits right above the action row, once', async () => {
    const target = await mountItem({ once: true, report: REPORT })
    const notes = target.querySelectorAll('[data-toast-once-note]')
    expect(notes).toHaveLength(1)
    expect(notes[0].textContent).toBe(tString('ui.toast.onceNote'))
    expect(notes[0].nextElementSibling?.classList.contains('toast-actions')).toBe(true)
  })

  it('closes the body when the toast has no action row', async () => {
    const target = await mountItem({ once: true })
    const notes = target.querySelectorAll('[data-toast-once-note]')
    expect(notes).toHaveLength(1)
    expect(target.querySelector('.toast-actions')).toBeNull()
    expect(notes[0].previousElementSibling?.classList.contains('toast-message')).toBe(true)
  })
})
