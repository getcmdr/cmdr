import { afterEach, describe, expect, it, vi } from 'vitest'
import { flushSync, mount, unmount } from 'svelte'
import { keptRow } from '#lib/file-operations/partly-done/test-left-behind.js'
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

it('says how many jobs left files behind once their notices became one', async () => {
  instance = mount(PartlyDoneManyToastContent, { target, props: { toastId: 't' } })
  flushSync()
  expect(target.textContent).toContain('4 jobs left files behind')
  await expectNoA11yViolations(target)
})
