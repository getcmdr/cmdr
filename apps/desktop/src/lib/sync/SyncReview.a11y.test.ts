/**
 * Tier 3 a11y tests for `SyncReview.svelte`: the groups with a guard refusal on top, a caution,
 * the older-overwrites-newer lead, and a permanent delete on a side with no Trash; then the
 * same review with a set-aside delete and nothing refused.
 */
import { afterEach, describe, expect, it } from 'vitest'
import { mount, tick, unmount } from 'svelte'
import { expectNoA11yViolations } from '#lib/test-a11y.js'
import type { SyncReview as SyncReviewData } from '#lib/tauri-commands/sync.js'
import SyncReview from './SyncReview.svelte'
import { createShownReview } from './shown-review.svelte'
import { REVIEW } from './sync-a11y-fixtures'

let cleanup: (() => void) | undefined
afterEach(() => {
  cleanup?.()
  cleanup = undefined
  document.body.innerHTML = ''
})

async function mountReview(review: SyncReviewData): Promise<HTMLElement> {
  const target = document.createElement('div')
  document.body.appendChild(target)
  const acceptance = createShownReview()
  acceptance.show(review)
  const props = {
    review,
    acceptance,
    busy: false,
    onAccept: (on: boolean) => {
      acceptance.accept(on)
    },
  }
  const component = mount(SyncReview, { target, props })
  cleanup = () => {
    void unmount(component)
  }
  await tick()
  return target
}

describe('SyncReview a11y', () => {
  it('a guard refusal, a caution, and a permanent delete have no violations', async () => {
    const target = await mountReview(REVIEW)
    expect(target.querySelector('.refusals')?.textContent).toContain('more than the 50% limit')
    const accept = target.querySelector<HTMLInputElement>('.refused [role="switch"]')
    expect(accept?.checked).toBe(false)
    expect(target.querySelector('.refused .switch-label')?.textContent).toBe('Delete 2 items anyway')
    expect(target.textContent).toContain('Older files replace newer ones')
    expect(target.textContent).toContain('That folder has no Trash')
    await expectNoA11yViolations(target)
  })

  it('offers no switch where something else stops the run too', async () => {
    const target = await mountReview({
      ...REVIEW,
      guards: { ...REVIEW.guards, refusals: [{ type: 'readOnlyTarget', side: 'right' }, ...REVIEW.guards.refusals] },
    })
    expect(target.querySelectorAll('.refusal')).toHaveLength(2)
    expect(target.querySelector('[role="switch"]')).toBeNull()
    await expectNoA11yViolations(target)
  })

  it('a set-aside delete with nothing refused has no violations', async () => {
    const target = await mountReview({
      ...REVIEW,
      guards: { refusals: [], warnings: [] },
      deletes: { left: 'trash', right: 'keepInDatedFolder' },
    })
    expect(target.querySelector('.refusals')).toBeNull()
    await expectNoA11yViolations(target)
  })
})
