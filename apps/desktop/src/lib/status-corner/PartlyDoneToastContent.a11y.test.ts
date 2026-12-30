import { afterEach, describe, expect, it, vi } from 'vitest'
import { flushSync, mount, unmount } from 'svelte'
import { FOUR, keptRow, tally } from '#lib/file-operations/partly-done/test-left-behind.js'
import { expectNoA11yViolations } from '#lib/test-a11y.js'
import PartlyDoneManyToastContent from './PartlyDoneManyToastContent.svelte'
import PartlyDoneToastContent from './PartlyDoneToastContent.svelte'

const show = vi.hoisted(() => vi.fn(() => Promise.resolve()))
vi.mock('#lib/tauri-commands/index.js', () => ({ requestForegroundOperation: show }))

vi.mock('#lib/file-operations/queue/queue-window.js', () => ({ openQueueWindow: vi.fn() }))
vi.mock('#lib/file-operations/queue/main-window-operations.svelte.js', () => ({
  getMainWindowOperationRows: () => ['a', 'b', 'c', 'd'].map((operationId) => ({ snapshot: keptRow({ operationId }) })),
}))

const target = document.createElement('div')
document.body.appendChild(target)
let instance: ReturnType<typeof mount> | undefined

afterEach(async () => {
  if (instance) await unmount(instance)
})

describe('PartlyDoneToastContent', () => {
  it('says the count and why, and opens the summary; it has no Retry', async () => {
    instance = mount(PartlyDoneToastContent, { target, props: { toastId: 't', snapshot: keptRow() } })
    flushSync()
    expect(target.textContent).toContain('Copied 696 of 700 files')
    expect(target.textContent).toContain('4 files couldn’t be copied. No permission.')
    await expectNoA11yViolations(target)

    const buttons = [...target.querySelectorAll('button')]
    expect(buttons.map((button) => button.textContent.trim())).toEqual(['Show the files'])
    buttons[0].click()
    expect(show).toHaveBeenCalledWith('op-1')
  })
})

it.each([
  ['copy', '369 files were already there. 4 files couldn’t be copied.'],
  ['move', '369 files were already there, and their originals stayed where they were. 4 files couldn’t be moved'],
] as const)('says how many were already there after a partly done rest of a %s', (operationType, text) => {
  const numbers = tally({ total: 3_000, done: 2_627, broughtBefore: 369 })
  const snapshot = keptRow({ operationType, notTransferred: { ...FOUR, tally: numbers } })
  instance = mount(PartlyDoneToastContent, { target, props: { toastId: 't', snapshot } })
  flushSync()
  expect(target.textContent).toContain('2,627 of 3,000 files')
  expect(target.textContent).toContain(text)
})

it('says how many jobs left files behind once their notices became one', async () => {
  instance = mount(PartlyDoneManyToastContent, { target, props: { toastId: 't' } })
  flushSync()
  expect(target.textContent).toContain('4 jobs left files behind')
  await expectNoA11yViolations(target)
})
