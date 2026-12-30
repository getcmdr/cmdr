/**
 * The message at the start after a crash (#2670): asked for at start and on the nudge, shown once,
 * and up until dismissed.
 */

import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { InterruptedJob } from '#lib/ipc/bindings.js'

const { addToast, takeInterruptedJobs } = vi.hoisted(() => ({
  addToast: vi.fn(),
  takeInterruptedJobs: vi.fn<() => Promise<InterruptedJob[]>>(),
}))
vi.mock('#lib/ui/toast/index.js', () => ({ addToast, dismissToast: vi.fn() }))

const unlisten = vi.fn()
let nudge: () => void = () => {}
vi.mock('#lib/tauri-commands/index.js', () => ({
  takeInterruptedJobs,
  onInterruptedJobsFound: (handler: () => void) => {
    nudge = handler
    return Promise.resolve(unlisten)
  },
}))
vi.mock('./InterruptedJobsToastContent.svelte', () => ({ default: 'content' }))

import { startInterruptedJobsNotice } from './interrupted-jobs'

const jobs: InterruptedJob[] = [
  {
    operationType: 'copy',
    started: true,
    reverses: null,
    extracts: false,
    summary: { source: 'a', destination: 'b', items: null },
  },
]

beforeEach(() => {
  vi.clearAllMocks()
  takeInterruptedJobs.mockResolvedValue([])
})

describe('startInterruptedJobsNotice', () => {
  it('says nothing after a run that finished everything', async () => {
    await startInterruptedJobsNotice()
    nudge()
    await vi.waitFor(() => {
      expect(takeInterruptedJobs).toHaveBeenCalledTimes(2)
    })
    expect(addToast).not.toHaveBeenCalled()
  })

  it('shows one message that stays until dismissed', async () => {
    takeInterruptedJobs.mockResolvedValueOnce(jobs)
    await startInterruptedJobsNotice()
    nudge()
    await vi.waitFor(() => {
      expect(takeInterruptedJobs).toHaveBeenCalledTimes(2)
    })
    expect(addToast).toHaveBeenCalledOnce()
    expect(addToast.mock.calls[0][1]).toMatchObject({ dismissal: 'persistent', props: { jobs } })
  })

  it('shows it on the nudge when the log opened after the window asked', async () => {
    await startInterruptedJobsNotice()
    takeInterruptedJobs.mockResolvedValueOnce(jobs)
    nudge()
    await vi.waitFor(() => {
      expect(addToast).toHaveBeenCalledOnce()
    })
  })

  it('goes on after a failed ask, and hands back the unsubscribe', async () => {
    takeInterruptedJobs.mockRejectedValueOnce(new Error('IPC down'))
    expect(await startInterruptedJobsNotice()).toBe(unlisten)
    expect(addToast).not.toHaveBeenCalled()
  })
})
