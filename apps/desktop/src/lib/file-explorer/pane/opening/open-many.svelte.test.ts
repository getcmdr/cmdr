/**
 * The question in front of a big selection: who gets which answer, and that a held Enter, the very
 * slip it asks about, can't say yes.
 */
import { afterEach, describe, expect, it, vi } from 'vitest'
import { mount, tick, unmount } from 'svelte'

vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
}))

import OpenManyPrompt from './OpenManyPrompt.svelte'
import { answerOpenMany, askToOpenMany, openManyCount } from './open-many-prompt.svelte'

let mounted: Record<string, unknown> | null = null

async function showPrompt(): Promise<void> {
  mounted = mount(OpenManyPrompt, { target: document.body })
  await tick()
}

function button(text: string): HTMLButtonElement {
  const found = Array.from(document.querySelectorAll('button')).find((b) => b.textContent.trim() === text)
  if (!found) throw new Error(`No "${text}" button`)
  return found
}

afterEach(async () => {
  answerOpenMany(false)
  if (mounted) await unmount(mounted)
  mounted = null
  document.body.innerHTML = ''
})

describe('the "Open 120 files?" question', () => {
  it('says how many, and answers yes only on its button', async () => {
    const answer = askToOpenMany(1000)
    await showPrompt()
    expect(document.body.textContent).toContain('Open 1,000 files?')
    button('Open all').click()
    await expect(answer).resolves.toBe(true)
    await tick()
    expect(document.querySelector('[role="dialog"], [role="alertdialog"]')).toBeNull()
  })

  it('answers no on Cancel', async () => {
    const answer = askToOpenMany(21)
    await showPrompt()
    button('Cancel').click()
    await expect(answer).resolves.toBe(false)
  })

  it('never opens on a held Enter: no button is the default, and the yes button has no focus', async () => {
    void askToOpenMany(21)
    await showPrompt()
    await tick()
    expect(document.activeElement).not.toBe(button('Open all'))
    const target = document.activeElement ?? document.body
    for (let i = 0; i < 5; i++) {
      target.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, repeat: i > 0 }))
    }
    expect(openManyCount()).toBe(21)
  })

  it('answers an older question no when a new one comes', async () => {
    const first = askToOpenMany(30)
    void askToOpenMany(40)
    await expect(first).resolves.toBe(false)
    expect(openManyCount()).toBe(40)
  })
})
