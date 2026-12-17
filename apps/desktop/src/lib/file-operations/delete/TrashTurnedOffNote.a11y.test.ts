/**
 * Tier 3 a11y tests for `TrashTurnedOffNote.svelte`: the delete dialog's quiet line
 * saying the trash is turned off in Settings, so this delete is permanent.
 */

import { describe, it, expect } from 'vitest'
import { mount, tick } from 'svelte'

import TrashTurnedOffNote from './TrashTurnedOffNote.svelte'
import { expectNoA11yViolations } from '#lib/test-a11y.js'

function mountNote(): HTMLElement {
  const target = document.createElement('div')
  document.body.appendChild(target)
  mount(TrashTurnedOffNote, { target })
  return target
}

describe('TrashTurnedOffNote', () => {
  it('default render has no a11y violations', async () => {
    const target = mountNote()
    await tick()
    await expectNoA11yViolations(target)
  })

  it('is announced as an alert, with the icon hidden from screen readers', async () => {
    const target = mountNote()
    await tick()
    const note = target.querySelector('[role="alert"]')
    expect(note).not.toBeNull()
    expect(note?.querySelector('#delete-warning-text')?.textContent).toContain('deleted permanently')
    expect(note?.querySelector('[aria-hidden="true"]')).not.toBeNull()
  })
})
