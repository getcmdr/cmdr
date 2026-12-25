/** Tier 3 a11y for the quiet line above a pane's list: its icon says nothing, its text does. */
import { describe, it, expect } from 'vitest'
import { createRawSnippet, mount, tick } from 'svelte'
import { expectNoA11yViolations } from '#lib/test-a11y.js'
import PaneNote from './PaneNote.svelte'
import { unlistedFilesText } from '../listing/unlisted-files-text'

describe('PaneNote a11y', () => {
  it('reads as its text and has no a11y violations', async () => {
    const target = document.createElement('div')
    document.body.appendChild(target)
    const children = createRawSnippet(() => ({ render: () => `<span>${unlistedFilesText(1)}</span>` }))
    mount(PaneNote, { target, props: { children } })
    await tick()
    expect(target.textContent.trim()).toBe('1 file in this archive isn’t listed: its name can’t be shown safely.')
    await expectNoA11yViolations(target)
  })
})
