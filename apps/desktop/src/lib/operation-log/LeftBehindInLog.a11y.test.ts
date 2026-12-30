import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { flushSync, mount, unmount } from 'svelte'
import type { ExecutionStatus } from '#lib/ipc/bindings.js'
import { expectNoA11yViolations } from '#lib/test-a11y.js'
import LeftBehindInLog from './LeftBehindInLog.svelte'

const detail = vi.hoisted(() => vi.fn<(id: string) => Promise<unknown>>())
vi.mock('#lib/tauri-commands/index.js', () => ({ getOperationLogDetail: detail }))

const target = document.createElement('div')
document.body.appendChild(target)
let instance: ReturnType<typeof mount> | undefined

beforeEach(() => {
  vi.useFakeTimers()
  detail.mockReset()
})
afterEach(async () => {
  if (instance) await unmount(instance)
  vi.useRealTimers()
})

async function show(kind: 'copy' | 'delete', status: ExecutionStatus): Promise<void> {
  instance = mount(LeftBehindInLog, { target, props: { opId: 'op-1', status, kind } })
  flushSync()
  await vi.advanceTimersByTimeAsync(200)
  flushSync()
}

it('lists what a partly done copy left behind, by reason, without a Retry', async () => {
  const item = {
    path: '/a/b',
    isFolder: false,
    files: 1,
    holdsUncounted: false,
    reason: 'inUse',
    originalStands: false,
  }
  detail.mockResolvedValue({ notTransferred: { files: 1, items: [item], notSure: [] } })
  await show('copy', 'partlyDone')
  expect(target.textContent).toContain('1 file stayed where it was:')
  expect(target.querySelector('[role="tree"]')?.textContent).toContain('In use by another app')
  expect(target.querySelector('button')).toBeNull()
  expect(target.querySelector('.hint')?.textContent).toBe('Close the files there.')
  vi.useRealTimers()
  await expectNoA11yViolations(target)
})

it('shows nothing when nothing stayed, and doesn’t ask about other kinds', async () => {
  detail.mockResolvedValue({ notTransferred: null })
  await show('copy', 'failed')
  expect(target.querySelector('[role="tree"]')).toBeNull()
  detail.mockClear()
  if (instance) await unmount(instance)
  await show('delete', 'failed')
  expect(detail).not.toHaveBeenCalled()
})
