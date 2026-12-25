/**
 * How an unsaved list change reaches the person (#1502): the main window asks the backend what's
 * unsaved at start and on each nudge, and shows one persistent warning per LIST until it's saved.
 */

import { describe, it, expect, vi, beforeEach } from 'vitest'
import type { UnsavedList } from '#lib/ipc/bindings.js'

const { addToast, dismissToast, getUnsavedLists } = vi.hoisted(() => ({
  addToast: vi.fn(),
  dismissToast: vi.fn(),
  getUnsavedLists: vi.fn<() => Promise<UnsavedList[]>>(),
}))
vi.mock('#lib/ui/toast/index.js', () => ({ addToast, dismissToast }))

const unlisten = vi.fn()
let nudge: (() => void) | null = null
vi.mock('#lib/tauri-commands/index.js', () => ({
  getUnsavedLists,
  retryUnsavedList: vi.fn(),
  onUnsavedListsChanged: (callback: () => void) => {
    nudge = callback
    return Promise.resolve(unlisten)
  },
}))

import { announceUnsavedList, startUnsavedListNotices, stopUnsavedListNotices } from './unsaved-lists'
import UnsavedListToastContent from './UnsavedListToastContent.svelte'

const servers: UnsavedList = {
  list: 'smb_servers',
  reason: 'blocked',
  change: { kind: 'added', name: 'testnas.local' },
  serial: 1,
}
const keys: UnsavedList = { list: 'sftp_host_keys', reason: 'disk_full', change: { kind: 'other' }, serial: 2 }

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
  /** Nudges, and waits until the answer it brought is on screen. */
  async function nudgeWith(lists: UnsavedList[]): Promise<void> {
    getUnsavedLists.mockResolvedValueOnce(lists)
    nudge?.()
    await vi.waitFor(() => {
      expect(getUnsavedLists.mock.settledResults.at(-1)?.value).toBe(lists)
    })
    await Promise.resolve()
  }

  it('shows what was unsaved already, then what a nudge brings', async () => {
    getUnsavedLists.mockResolvedValueOnce([servers])
    await startUnsavedListNotices()
    expect(addToast).toHaveBeenCalledOnce()
    await nudgeWith([servers, keys])
    expect(addToast).toHaveBeenCalledTimes(2)
  })

  it('closes a list’s notice once its change is on disk', async () => {
    getUnsavedLists.mockResolvedValueOnce([servers, keys])
    await startUnsavedListNotices()
    await nudgeWith([keys])
    expect(dismissToast.mock.calls).toEqual([['unsaved-list:smb_servers']])
  })

  it('raises a notice again for a new change only, so a closed one stays closed', async () => {
    getUnsavedLists.mockResolvedValueOnce([servers])
    await startUnsavedListNotices()
    await nudgeWith([servers])
    expect(addToast).toHaveBeenCalledOnce()
    await nudgeWith([{ ...servers, serial: 3 }])
    expect(addToast).toHaveBeenCalledTimes(2)
  })

  it('keeps going when the lists can’t be fetched, and stops listening on stop', async () => {
    getUnsavedLists.mockRejectedValueOnce(new Error('IPC down'))
    await startUnsavedListNotices()
    expect(addToast).not.toHaveBeenCalled()
    stopUnsavedListNotices()
    expect(unlisten).toHaveBeenCalledOnce()
  })
})
