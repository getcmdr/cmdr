/** Tier-3 a11y: the notice, the message about files that stayed closed, and the big-selection question. */
import { afterEach, describe, expect, it, vi } from 'vitest'
import { mount, tick } from 'svelte'
import { expectNoA11yViolations } from '#lib/test-a11y.js'

const m = vi.hoisted(() => ({ dismissToast: vi.fn(), openSettings: vi.fn(() => Promise.resolve()) }))
vi.mock('#lib/ui/toast/index.js', () => ({ dismissToast: m.dismissToast }))
vi.mock('#lib/settings/settings-window.js', () => ({
  openSettingsWindow: m.openSettings,
  settingAnchorId: (id: string) => `setting-${id}`,
}))
vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
}))

import OpenManyDialog from './OpenManyDialog.svelte'
import OpenManyPrompt from './OpenManyPrompt.svelte'
import SelectionHintToastContent from './SelectionHintToastContent.svelte'
import SelectionProblemsToastContent from './SelectionProblemsToastContent.svelte'

const target = (): HTMLElement => document.body.appendChild(document.createElement('div'))

function click(text: string): void {
  const found = Array.from(document.querySelectorAll('button')).find((b) => b.textContent.trim() === text)
  if (!found) throw new Error(`No "${text}" button`)
  found.click()
}

afterEach(() => {
  document.body.innerHTML = ''
  vi.clearAllMocks()
})

describe('the notice pointing to the setting', () => {
  it('has no violations, and leads to the row', async () => {
    const at = target()
    mount(SelectionHintToastContent, { target: at, props: { toastId: 'hint' } })
    await tick()
    await expectNoA11yViolations(at)
    click('Open settings')
    expect(m.dismissToast).toHaveBeenCalledWith('hint')
    expect(m.openSettings).toHaveBeenCalledExactlyOnceWith(
      'enter-opens-selection-toast',
      ['Behavior', 'Opening files'],
      'setting-behavior.enterOpensSelection',
    )
  })

  it('goes away on Dismiss, opening nothing', async () => {
    mount(SelectionHintToastContent, { target: target(), props: { toastId: 'hint' } })
    await tick()
    click('Dismiss')
    expect(m.dismissToast).toHaveBeenCalledWith('hint')
    expect(m.openSettings).not.toHaveBeenCalled()
  })
})

describe('the message about files that stayed closed', () => {
  it('has no violations, and says how many of how many, why, and which', async () => {
    const at = target()
    const closed = ['a.mkv', 'b.mkv', 'c.mkv', 'd.mkv'].map((name) => ({
      path: `/dir/${name}`,
      reason: { type: 'gone' as const },
    }))
    mount(SelectionProblemsToastContent, { target: at, props: { closed, total: 9 } })
    await tick()
    await expectNoA11yViolations(at)
    expect(at.textContent).toContain('4 of 9 files didn’t open')
    expect(Array.from(at.querySelectorAll('li')).map((li) => li.textContent.trim())).toEqual([
      'a.mkv',
      'b.mkv',
      'c.mkv',
      'and 1 more',
    ])
  })
})

describe('the question in front of a big selection', () => {
  it('has no violations', async () => {
    const at = target()
    mount(OpenManyDialog, { target: at, props: { count: 34, onOpen: () => {}, onCancel: () => {} } })
    await tick()
    await expectNoA11yViolations(at)
  })

  it('draws nothing while there is no question', async () => {
    const at = target()
    mount(OpenManyPrompt, { target: at })
    await tick()
    expect(at.querySelector('*')).toBeNull()
  })
})
