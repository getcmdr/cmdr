/** Tier 3 a11y tests for `InterruptedJobsToastContent.svelte`: one job, several, and an undo. */

import { beforeEach, describe, it, vi } from 'vitest'
import { mount, tick } from 'svelte'
import type { InterruptedJobs } from '#lib/ipc/bindings.js'
import { expectNoA11yViolations } from '#lib/test-a11y.js'

vi.mock('#lib/ui/toast/index.js', () => ({ dismissToast: (): void => {} }))
vi.mock('#lib/operation-log/operation-log-trigger.svelte.js', () => ({ openOperationLog: () => Promise.resolve() }))

import InterruptedJobsToastContent from './InterruptedJobsToastContent.svelte'

const summary = { source: 'Photos', destination: 'Backup', items: null }
const cases: Record<string, InterruptedJobs> = {
  'one job': { count: 1, operationType: 'copy', reverses: null, summary },
  'several jobs': { count: 3, operationType: 'sync', reverses: null, summary },
  'an undo': { count: 1, operationType: 'move', reverses: 'move', summary: { ...summary, destination: null } },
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
