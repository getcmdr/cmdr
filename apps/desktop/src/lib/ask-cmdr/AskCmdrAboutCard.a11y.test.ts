/**
 * Tier 3 a11y tests for `AskCmdrAboutCard.svelte`, over the gallery's cards: the facts line is a real disclosure that
 * names what it opens, and neither its take, its warnings, nor its facts break a rule, folded or open.
 */

import { afterEach, describe, expect, it, vi } from 'vitest'
import { flushSync, mount, tick, unmount } from 'svelte'
import AskCmdrAboutCard from './AskCmdrAboutCard.svelte'
import { handedCard } from './ask-cmdr-about-card-fixture'
import { expectNoA11yViolations } from '#lib/test-a11y.js'

vi.mock('#lib/settings/settings-window.js', () => ({ openSettingsWindow: vi.fn(() => Promise.resolve()) }))

let mounted: ReturnType<typeof mount> | null = null

afterEach(() => {
  if (mounted) void unmount(mounted)
  mounted = null
  document.body.innerHTML = ''
})

describe('AskCmdrAboutCard a11y', () => {
  it.each([
    'verdict-done',
    'verdict-often-wrong',
    'verdict-untested',
    'verdict-stopped',
    'verdict-ai-off',
    'verdict-long',
  ])('%s has no violations, folded or open, and its line names what it opens', async (id) => {
    const target = document.createElement('div')
    document.body.appendChild(target)
    mounted = mount(AskCmdrAboutCard, { target, props: { card: handedCard(id), revealPath: () => Promise.resolve() } })
    flushSync()
    await tick()
    const toggle = target.querySelector<HTMLButtonElement>('button[aria-expanded]')
    const facts = document.getElementById(toggle?.getAttribute('aria-controls') ?? '')
    for (let press = 0; press < 2; press++) {
      expect(facts?.hidden).toBe(toggle?.getAttribute('aria-expanded') === 'false')
      await expectNoA11yViolations(target)
      toggle?.click()
      flushSync()
    }
  })
})
