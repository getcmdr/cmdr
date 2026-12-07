/**
 * How an unsaved list change reaches the person (#1502): the main window drains the backend's
 * queue at start and on each nudge, and shows one persistent warning per LIST.
 */

import { describe, it, expect, vi, beforeEach } from 'vitest'
import type { UnsavedList } from '#lib/ipc/bindings.js'

const { addToast, takeUnsavedLists } = vi.hoisted(() => ({
  addToast: vi.fn(),
  takeUnsavedLists: vi.fn<() => Promise<UnsavedList[]>>(),
}))
vi.mock('#lib/ui/toast/index.js', () => ({ addToast, dismissToast: vi.fn() }))

const unlisten = vi.fn()
let nudge: (() => void) | null = null
vi.mock('#lib/tauri-commands/index.js', () => ({
  takeUnsavedLists,
  retryUnsavedList: vi.fn(),
  onUnsavedListQueued: (callback: () => void) => {
    nudge = callback
    return Promise.resolve(unlisten)
  },
}))

import { announceUnsavedList, startUnsavedListNotices, stopUnsavedListNotices } from './unsaved-lists'
import UnsavedListToastContent from './UnsavedListToastContent.svelte'

const servers: UnsavedList = { list: 'smb_servers', reason: 'blocked' }
const keys: UnsavedList = { list: 'sftp_host_keys', reason: 'disk_full' }

beforeEach(() => {
  stopUnsavedListNotices()
  vi.clearAllMocks()
  nudge = null
})

describe('announceUnsavedList', () => {
  it('raises a persistent warning carrying the list and reason', () => {
    announceUnsavedList(servers)
    const [content, options] = addToast.mock.calls.at(-1) as [unknown, Record<string, unknown>]
    expect(content).toBe(UnsavedListToastContent)
    expect(options).toMatchObject({ level: 'warn', dismissal: 'persistent', props: { unsaved: servers } })
  })

  it('keeps one toast per list, and one each for two lists', () => {
    announceUnsavedList(servers)
    announceUnsavedList({ ...servers, reason: 'other' })
    announceUnsavedList(keys)
    const ids = addToast.mock.calls.map((call) => (call[1] as { id: string }).id)
    expect(ids[0]).toBe(ids[1])
    expect(ids[2]).not.toBe(ids[0])
  })
})

describe('startUnsavedListNotices', () => {
  it('shows what was queued, then what a nudge brings', async () => {
    takeUnsavedLists.mockResolvedValueOnce([servers]).mockResolvedValueOnce([keys])
    await startUnsavedListNotices()
    expect(addToast).toHaveBeenCalledOnce()

    nudge?.()
    await vi.waitFor(() => {
      expect(addToast).toHaveBeenCalledTimes(2)
    })
  })

  it('keeps going when the queue can’t be read, and stops listening on stop', async () => {
    takeUnsavedLists.mockRejectedValueOnce(new Error('IPC down'))
    await startUnsavedListNotices()
    expect(addToast).not.toHaveBeenCalled()
    stopUnsavedListNotices()
    expect(unlisten).toHaveBeenCalledOnce()
  })
})
