/**
 * What a person sees and can reach while the next answer is on its way: the list doesn't
 * blink, and the rows it keeps are nobody's answer. The rules are the runner's
 * (`query-runner.waiting.test.ts`); these pin that every surface of the dialog asks it.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mount, tick, unmount } from 'svelte'
import { writable } from 'svelte/store'
import QueryDialog from './QueryDialog.svelte'
import type { QueryAnswer } from './result-paging'
import { makeQueryDialogConfig, sampleEntries } from './test-helpers'

vi.mock('#lib/tauri-commands/index.js', () => ({
  notifyDialogOpened: () => Promise.resolve(),
  notifyDialogClosed: () => Promise.resolve(),
}))
vi.mock('#lib/settings/index.js', () => ({
  getSetting: (key: string) => (key === 'search.autoApply' ? true : undefined),
  onSpecificSettingChange: () => () => {},
}))
vi.mock('#lib/icon-cache.js', () => ({
  iconCacheVersion: writable(0),
  getCachedIcon: () => undefined,
  getCachedCustomFolderIcon: () => undefined,
}))

const acted = vi.fn()
let answers: ((answer: QueryAnswer) => void)[] = []
let cleanup: () => void = () => {}

async function pass(ms: number): Promise<void> {
  await vi.advanceTimersByTimeAsync(ms)
  await tick()
}

function find(selector: string): HTMLElement | null {
  return document.body.querySelector<HTMLElement>(selector)
}

const rows = () => document.body.querySelectorAll('.result-row').length
const status = () => find('.status-text')?.textContent.trim()
const field = () => find('.query-bar input') as HTMLInputElement

async function type(text: string): Promise<void> {
  field().value = text
  field().dispatchEvent(new Event('input', { bubbles: true }))
  await tick()
}

function press(key: string, altKey = false): void {
  field().dispatchEvent(new KeyboardEvent('keydown', { key, altKey, bubbles: true, cancelable: true }))
}

/** A dialog whose list shows three rows for `report`. */
beforeEach(async () => {
  vi.useFakeTimers()
  vi.spyOn(HTMLElement.prototype, 'offsetHeight', 'get').mockReturnValue(436)
  acted.mockClear()
  answers = []
  const config = makeQueryDialogConfig({
    autoApplyDelayMs: () => 200,
    runQuery: () => new Promise((resolve) => answers.push(resolve)),
    onRowMenu: acted,
    primaryAction: { label: 'All', shortcut: 'primaryAction', handler: acted },
    secondaryAction: { label: 'Go', shortcut: 'enter', handler: acted },
  })
  const target = document.body.appendChild(document.createElement('div'))
  const component = mount(QueryDialog, { target, props: { config } })
  cleanup = () => {
    void unmount(component)
    target.remove()
  }
  await pass(0)
  await type('report')
  await pass(200)
  answers[0]({ entries: sampleEntries(3), totalCount: 3 })
  await pass(0)
})

afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
  vi.useRealTimers()
})

describe('typing on over a list', () => {
  it('keeps the rows drawn and the status bar in place, with the old count gone', async () => {
    expect(rows()).toBe(3)
    expect(status()).toContain('3')

    await type('report inv')
    for (const wait of [0, 200, 250]) {
      await pass(wait)
      expect(rows()).toBe(3)
      expect(status()).toBe('')
      expect(find('.status-bar')?.classList.contains('is-empty')).toBe(false)
      expect(document.body.textContent).not.toContain('Searching…')
    }
  })

  it('says “Searching…” in the status bar after 300 ms, with the rows still there', async () => {
    await type('report inv')
    await pass(200)
    await pass(300)
    expect(status()).toBe('Searching…')
    expect(rows()).toBe(3)
    expect(find('.results-well .spinner')).toBeNull()

    answers[1]({ entries: sampleEntries(2), totalCount: 2 })
    await pass(0)
    expect(rows()).toBe(2)
    expect(status()).toContain('2')
    expect(find('.results-container')?.hasAttribute('inert')).toBe(false)
  })

  it('lets nothing act on the old rows', async () => {
    await type('report inv')
    await pass(200)

    const row = find('.result-row')
    row?.click()
    row?.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }))
    row?.dispatchEvent(new MouseEvent('mousemove', { bubbles: true }))
    press('ArrowDown')
    for (const button of document.body.querySelectorAll<HTMLButtonElement>('.query-dialog__actions button'))
      button.click()
    press('Enter', true)
    await pass(0)
    expect(acted).not.toHaveBeenCalled()
    expect(find('.results-container')?.hasAttribute('inert')).toBe(true)
  })

  it('doesn’t name them to a screen reader', async () => {
    expect(field().getAttribute('aria-expanded')).toBe('true')
    await type('report inv')
    expect(field().getAttribute('aria-expanded')).toBe('false')
    expect(field().hasAttribute('aria-activedescendant')).toBe(false)
    expect(find('.status-bar [aria-live]')?.textContent).toBe('')
  })

  it('empties with the field', async () => {
    await type('')
    expect(rows()).toBe(0)
    expect(find('.results-well')?.style.flexBasis).toBe('')
  })

  it('empties with the mode, and holds its height until the answer', async () => {
    press('r', true)
    await pass(0)
    expect(rows()).toBe(0)
    expect(find('.results-well')?.style.flexBasis).toBe('436px')
    await pass(200)
    answers[1]({ entries: sampleEntries(1), totalCount: 1 })
    await pass(0)
    expect(rows()).toBe(1)
    expect(find('.results-well')?.style.flexBasis).toBe('')
  })
})

describe('typing on over “No files match”', () => {
  it('doesn’t claim it of the new text, and holds the height', async () => {
    await type('zzz')
    await pass(200)
    answers[1]({ entries: [], totalCount: 0 })
    await pass(0)
    expect(find('.no-results')).not.toBeNull()

    await type('zzzz')
    expect(find('.no-results')).toBeNull()
    expect(find('.results-well')?.style.flexBasis).toBe('436px')
    await pass(200)
    await pass(299)
    expect(document.body.textContent).not.toContain('Searching…')
    await pass(1)
    expect(document.body.textContent).toContain('Searching…')
  })
})
