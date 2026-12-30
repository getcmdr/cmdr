/** Tier 3 a11y tests for `InterruptedJobsToastContent.svelte`: one job, several, and an undo. */

import { beforeEach, describe, it, vi } from 'vitest'
import { mount, tick } from 'svelte'
import type { InterruptedJob } from '#lib/ipc/bindings.js'
import { expectNoA11yViolations } from '#lib/test-a11y.js'

vi.mock('#lib/ui/toast/index.js', () => ({ dismissToast: (): void => {} }))
vi.mock('#lib/operation-log/operation-log-trigger.svelte.js', () => ({ openOperationLog: () => Promise.resolve() }))

import InterruptedJobsToastContent from './InterruptedJobsToastContent.svelte'

const summary = { source: 'Photos', destination: 'Backup', items: null }
const copy: InterruptedJob = { operationType: 'copy', started: true, reverses: null, extracts: false, summary }
const cases: Record<string, InterruptedJob[]> = {
  'one job': [copy],
  'several jobs': [copy, copy, copy, copy, copy],
  'an undo': [{ ...copy, operationType: 'move', reverses: 'move', summary: { ...summary, destination: null } }],
}

beforeEach(() => {
  document.body.innerHTML = ''
})

describe('InterruptedJobsToastContent a11y', () => {
  for (const [name, jobs] of Object.entries(cases)) {
    it(`${name} has no a11y violations`, async () => {
      const target = document.createElement('div')
      document.body.appendChild(target)
      mount(InterruptedJobsToastContent, { target, props: { toastId: 'toast-1', jobs } })
      await tick()
      await expectNoA11yViolations(target)
    })
  }
})
