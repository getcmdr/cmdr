/**
 * The card a chat continued from, as the thread draws it: a question, the AI take under its label and warning, and
 * Cmdr's facts behind a disclosure. Mounted through `AskCmdrMessage`, over the gallery's cards.
 */

import { afterEach, describe, expect, it, vi } from 'vitest'
import { flushSync, mount, tick, unmount } from 'svelte'
import type { AboutCardView } from '#lib/ipc/bindings.js'
import { findTextRanges } from '#lib/ui/find-in-dom.js'
import AskCmdrMessage from './AskCmdrMessage.svelte'
import { messageMarkdown } from './ask-cmdr-message-copy'
import { handedCard } from './ask-cmdr-about-card-fixture'

const { openSettingsWindow } = vi.hoisted(() => ({ openSettingsWindow: vi.fn(() => Promise.resolve()) }))
vi.mock('#lib/settings/settings-window.js', () => ({ openSettingsWindow }))

let mounted: ReturnType<typeof mount> | null = null

afterEach(() => {
  if (mounted) void unmount(mounted)
  mounted = null
  document.body.innerHTML = ''
})

const revealPath = vi.fn(() => Promise.resolve())

async function render(card: AboutCardView): Promise<HTMLElement> {
  const target = document.createElement('div')
  document.body.appendChild(target)
  mounted = mount(AskCmdrMessage, { target, props: { message: { kind: 'aboutCard', id: null, card }, revealPath } })
  flushSync()
  await tick()
  return target
}

function toggle(target: HTMLElement): HTMLButtonElement {
  const found = target.querySelector<HTMLButtonElement>('.facts-toggle')
  if (!found) throw new Error('no facts line')
  return found
}

const shown = (target: HTMLElement): string => target.textContent.replace(/\s+/g, ' ').trim()

const HOSTILE = '<img src=x onerror=alert(1)> **safe** [click](https://evil.example)'

describe('a card with a take', () => {
  it('asks what the item is and answers with the labeled take, the facts folded', async () => {
    const card = handedCard()
    const target = await render(card)
    expect(target.querySelector('.bubble')?.textContent).toBe(`What is ${card.item.name}?`)
    expect(shown(target)).toContain('AI wrote this')
    expect(shown(target)).toContain('From the card’s facts. Cmdr didn’t look inside.')
    expect(target.querySelector('[data-take-text]')?.textContent).toBe(card.take?.text)
    expect(target.querySelector('[data-verdict-trust]')).toBeNull()
    expect(shown(target)).not.toContain('Unfinished')
    expect(toggle(target).getAttribute('aria-expanded')).toBe('false')
    expect(target.querySelector('[data-section]')).toBeNull()
  })

  it('unfolds the facts with What removing it means, says when Cmdr looked, and folds them again', async () => {
    const target = await render(handedCard())
    toggle(target).click()
    flushSync()
    expect(toggle(target).getAttribute('aria-expanded')).toBe('true')
    expect(document.getElementById(toggle(target).getAttribute('aria-controls') ?? '')?.hidden).toBe(false)
    expect(target.querySelectorAll('[data-section]').length).toBeGreaterThan(0)
    expect(target.querySelector('[data-removal]')).not.toBeNull()
    expect(shown(target)).toContain('As of ')
    toggle(target).click()
    flushSync()
    expect(target.querySelector('[data-section]')).toBeNull()
  })

  it.each(['oftenWrong', 'untested'] as const)('warns about a model that is %s', async (trust) => {
    const base = handedCard()
    if (!base.take) throw new Error('no take')
    const target = await render({ ...base, take: { ...base.take, trust } })
    expect(target.querySelector(`[data-verdict-trust="${trust}"]`)).not.toBeNull()
  })

  it('marks a take that never finished, and says nothing about contents it can’t name', async () => {
    const base = handedCard('verdict-stopped')
    if (!base.take) throw new Error('no take')
    const target = await render({ ...base, take: { ...base.take, contents: null } })
    expect(shown(target)).toContain('Unfinished')
    expect(target.querySelector('.given')).toBeNull()
  })

  it('renders a hostile take and name literally', async () => {
    const base = handedCard()
    if (!base.take) throw new Error('no take')
    const target = await render({
      ...base,
      item: { ...base.item, name: HOSTILE },
      take: { ...base.take, text: HOSTILE },
    })
    toggle(target).click()
    flushSync()
    expect(target.querySelector('img, a, strong')).toBeNull()
    expect(target.querySelector('[data-take-text]')?.textContent).toBe(HOSTILE)
    expect(target.querySelector('.bubble')?.textContent).toBe(`What is ${HOSTILE}?`)
  })

  it('is found by the rail’s find: the question, the take, and the facts once open', async () => {
    const card = handedCard()
    const target = await render(card)
    expect(findTextRanges(target, `What is ${card.item.name}`)).toHaveLength(1)
    expect(findTextRanges(target, 'installer disk image')).toHaveLength(1)
    expect(findTextRanges(target, 'As of')).toHaveLength(0)
    toggle(target).click()
    flushSync()
    expect(findTextRanges(target, 'As of')).toHaveLength(1)
  })

  it('copies the take’s own text, and nothing when there is none', () => {
    const card = handedCard()
    expect(messageMarkdown({ kind: 'aboutCard', id: 1, card })).toBe(card.take?.text)
    expect(messageMarkdown({ kind: 'aboutCard', id: 1, card: { ...card, take: null } })).toBeNull()
  })
})

describe('a card with no take', () => {
  it('opens on the facts, with no AI label', async () => {
    const target = await render(handedCard('verdict-ai-off'))
    expect(toggle(target).getAttribute('aria-expanded')).toBe('true')
    expect(shown(target)).not.toContain('AI wrote this')
    expect(target.querySelector('[data-removal]')).not.toBeNull()
  })

  it('shows a place a fact names in a pane', async () => {
    const target = await render(handedCard('verdict-long', { take: null }))
    target.querySelector<HTMLButtonElement>('.place')?.click()
    expect(revealPath).toHaveBeenCalledWith({ path: expect.any(String) as string, kind: 'folder' })
  })
})
