/**
 * Tier-3 a11y for `ActivityRow`: one audit per row kind, plus the "and N more" link folded
 * and opened. A row is an `<li>`, so each mounts inside a `<ul>` the way the window lists them.
 */

import { describe, it, expect, afterEach } from 'vitest'
import { mount, tick, unmount } from 'svelte'
import type { ActivityDetail, ActivityEntry, ActivitySource } from '#lib/ipc/bindings.js'
import ActivityRow from './ActivityRow.svelte'
import { CONSENT, FILE_CHANGE, MANY_READS, MEMORY, PROPOSAL, QUIET, READ, entry } from './activity-test-fixtures'
import { expectNoA11yViolations } from '#lib/test-a11y'

let mounted: ReturnType<typeof mount> | null = null

afterEach(async () => {
  if (mounted) await unmount(mounted)
  mounted = null
  document.body.innerHTML = ''
})

async function mountRow(row: ActivityEntry): Promise<HTMLElement> {
  const target = document.createElement('ul')
  document.body.appendChild(target)
  mounted = mount(ActivityRow, { target, props: { entry: row } })
  await tick()
  return target
}

const wake: ActivitySource = { type: 'askCmdr', trigger: 'wake' }

const KINDS: [string, ActivityDetail, ActivitySource?][] = [
  ['read', READ],
  ['memory write', MEMORY],
  ['quiet wake', QUIET, wake],
  ['proposal', PROPOSAL],
  ['file change', FILE_CHANGE, { type: 'outsideClient', clientName: null }],
  ['security', CONSENT, { type: 'person' }],
]

describe('ActivityRow a11y', () => {
  for (const [name, detail, source] of KINDS) {
    it(`a ${name} row has no a11y violations`, async () => {
      const target = await mountRow(entry(1, detail, source))
      expect(target.querySelector(`[data-activity-kind="${detail.kind}"]`)).not.toBeNull()
      await expectNoA11yViolations(target)
    })
  }

  it('a long path list with its "and N more" link has no a11y violations, folded and opened', async () => {
    const target = await mountRow(entry(1, MANY_READS))
    const more = target.querySelector<HTMLButtonElement>('.more button')
    expect(more).not.toBeNull()
    expect(more?.getAttribute('aria-expanded')).toBe('false')
    await expectNoA11yViolations(target)

    more?.click()
    await tick()
    expect(target.querySelector('.more button')).toBeNull()
    expect(target.querySelector('.more')?.textContent.trim()).not.toBe('')
    await expectNoA11yViolations(target)
  })
})
