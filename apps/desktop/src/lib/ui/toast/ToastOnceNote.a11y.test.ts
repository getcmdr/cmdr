/**
 * Tier 3 a11y tests for `ToastOnceNote.svelte`.
 *
 * The "You'll only see this once." line of a once-ever toast: plain text in a `<p>`, small and
 * tertiary-colored, inside the toast's content (so the toast's spoken text includes it). axe
 * checks it adds nothing that clashes, including its color contrast.
 */
import { describe, it } from 'vitest'
import { mount, tick } from 'svelte'
import ToastOnceNote from './ToastOnceNote.svelte'
import { expectNoA11yViolations } from '#lib/test-a11y.js'

describe('ToastOnceNote a11y', () => {
  it('the note has no a11y violations', async () => {
    const target = document.createElement('div')
    document.body.appendChild(target)
    mount(ToastOnceNote, { target })
    await tick()
    await expectNoA11yViolations(target)
  })
})
