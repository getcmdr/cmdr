/** One accessibility audit for the summary, its buttons, and the stop dialog's numbers. The tree's own is in
 *  `LeftFilesTree.svelte.test.ts`. */

import { afterEach, describe, expect, it, vi } from 'vitest'
import { flushSync, mount, unmount } from 'svelte'
import { expectNoA11yViolations } from '#lib/test-a11y.js'
import LeftFilesTree from './LeftFilesTree.svelte'
import PartlyDoneActions from './PartlyDoneActions.svelte'
import PartlyDoneSummary from './PartlyDoneSummary.svelte'
import StoppedTally from './StoppedTally.svelte'
import { leftFilesOf } from './left-files'
import { tallyLines } from './partly-done-wording'
import { completed, FOUR, tally } from './test-left-behind'

vi.mock('#lib/tauri-commands/index.js', () => ({ getKeptOperation: vi.fn() }))

const target = document.createElement('div')
document.body.appendChild(target)
let instance: ReturnType<typeof mount> | undefined

afterEach(async () => {
  if (instance) await unmount(instance)
})

async function audit(): Promise<void> {
  flushSync()
  await expectNoA11yViolations(target)
}

describe('files left behind', () => {
  it('the summary', async () => {
    instance = mount(PartlyDoneSummary, {
      target,
      props: {
        event: completed(),
        elapsedMs: 2_000,
        retryOf: null,
        sourceName: 'photos',
        destinationName: 'backup',
        onShowInLog: vi.fn(),
        refusal: 'Backup isn’t connected',
      },
    })
    await audit()
  })

  it.each(['waiting', 'ready', 'starting'] as const)('its buttons, with Retry %s', async (retry) => {
    const doneUndo = { state: { kind: 'waiting' as const }, dispatching: false, request: vi.fn() }
    instance = mount(PartlyDoneActions, { target, props: { doneUndo, retry, onRetry: vi.fn(), onClose: vi.fn() } })
    await audit()
    expect(target.querySelectorAll('button')).toHaveLength(3)
  })

  it('the numbers of a stopped move', async () => {
    const numbers = tally({ total: 100, done: 30, inBothPlaces: 10, notTransferred: 4, notSure: 3, notReached: 53 })
    const lines = tallyLines(numbers, true, { source: 'photos', destination: 'backup' }) ?? []
    instance = mount(StoppedTally, { target, props: { lines, operationId: 'op-1' } })
    await audit()
  })

  it('the list', async () => {
    instance = mount(LeftFilesTree, { target, props: { left: leftFilesOf(FOUR) } })
    await audit()
  })
})
