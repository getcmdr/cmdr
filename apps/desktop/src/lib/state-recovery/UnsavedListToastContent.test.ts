/**
 * What the unsaved-list notice says and what "Try again" does (#1502): a change that didn't save
 * names its list and the reason, and the retry either clears the notice or tells the new reason.
 */

import { describe, it, expect, vi, beforeEach } from 'vitest'
import { mount, tick } from 'svelte'
import type { SaveRetry, SavedList, UnsavedList, UnsavedReason } from '#lib/ipc/bindings.js'
import { withPlatform } from '#lib/platform/test-platform.js'

const { retryUnsavedList, dismissToast, addToast } = vi.hoisted(() => ({
  retryUnsavedList: vi.fn<(list: SavedList) => Promise<SaveRetry>>(),
  dismissToast: vi.fn(),
  addToast: vi.fn(),
}))
vi.mock('#lib/tauri-commands/index.js', () => ({ retryUnsavedList }))
vi.mock('#lib/ui/toast/index.js', () => ({ dismissToast, addToast }))

import UnsavedListToastContent from './UnsavedListToastContent.svelte'

function added(list: SavedList, reason: UnsavedReason): UnsavedList {
  return { list, reason, change: { kind: 'added', name: 'testnas.local' }, serial: 1 }
}

async function mountNotice(unsaved: UnsavedList): Promise<HTMLElement> {
  const target = document.createElement('div')
  document.body.appendChild(target)
  mount(UnsavedListToastContent, { target, props: { toastId: 'toast-1', unsaved } })
  await tick()
  return target
}

function labels(target: HTMLElement): string[] {
  return [...target.querySelectorAll('button')].map((b) => b.textContent.trim())
}

function click(target: HTMLElement, label: string): void {
  const button = [...target.querySelectorAll('button')].find((b) => b.textContent.trim() === label)
  expect(button, `a "${label}" button`).toBeDefined()
  button?.click()
}

beforeEach(() => {
  document.body.innerHTML = ''
  vi.clearAllMocks()
  withPlatform('windows')
})

describe('the unsaved-list notice', () => {
  it('names the change, the list, and why, and offers Try again', async () => {
    const target = await mountNotice(added('smb_servers', 'blocked'))
    expect(target.textContent).toContain('Cmdr couldn’t add “testnas.local” to your Servers list')
    expect(target.textContent).toContain('Another app, like an antivirus or backup tool, may have been using the file.')
    expect(labels(target)).toEqual(['Dismiss', 'Try again'])
  })

  it('names a removal and an edit, and speaks of changes when there is no single one', async () => {
    const base = added('smb_servers', 'other')
    const removed = await mountNotice({ ...base, change: { kind: 'removed', name: 'testnas.local' } })
    expect(removed.textContent).toContain('Cmdr couldn’t remove “testnas.local” from your Servers list')
    const changed = await mountNotice({ ...base, change: { kind: 'changed', name: 'testnas.local' } })
    expect(changed.textContent).toContain('Cmdr couldn’t save your change to “testnas.local” in your Servers list')
    const several = await mountNotice({ ...base, change: { kind: 'other' } })
    expect(several.textContent).toContain('Cmdr couldn’t save your changes to your Servers list')
  })

  it('closes and confirms when Try again lands the change', async () => {
    retryUnsavedList.mockResolvedValueOnce({ kind: 'saved' })
    const target = await mountNotice(added('sftp_servers', 'other'))
    click(target, 'Try again')
    await vi.waitFor(() => {
      expect(dismissToast).toHaveBeenCalledWith('toast-1')
    })
    expect(retryUnsavedList).toHaveBeenCalledWith('sftp_servers')
    expect(addToast).toHaveBeenCalledWith('Your change is saved now.', { level: 'info' })
  })

  it('closes quietly when a later save already landed it', async () => {
    retryUnsavedList.mockResolvedValueOnce({ kind: 'nothing_pending' })
    const target = await mountNotice(added('s3_places', 'other'))
    click(target, 'Try again')
    await vi.waitFor(() => {
      expect(dismissToast).toHaveBeenCalledWith('toast-1')
    })
    expect(addToast).not.toHaveBeenCalled()
  })

  it('stays up with the new reason when Try again still doesn’t land', async () => {
    retryUnsavedList.mockResolvedValueOnce({ kind: 'unsaved', reason: 'disk_full' })
    const target = await mountNotice(added('webdav_servers', 'blocked'))
    click(target, 'Try again')
    await vi.waitFor(() => {
      expect(target.textContent).toContain('Your disk is full.')
    })
    expect(dismissToast).not.toHaveBeenCalled()
  })

  it('stays up when the retry call itself doesn’t go through', async () => {
    retryUnsavedList.mockRejectedValueOnce(new Error('IPC down'))
    const target = await mountNotice(added('nfs_places', 'other'))
    click(target, 'Try again')
    await vi.waitFor(() => {
      expect(retryUnsavedList).toHaveBeenCalledOnce()
    })
    expect(dismissToast).not.toHaveBeenCalled()
    expect(labels(target)).toContain('Try again')
  })

  it('offers no Try again for a file that didn’t load, since a retry can’t help', async () => {
    const target = await mountNotice(added('smb_shares', 'not_loaded'))
    expect(target.textContent).toContain('so it’s leaving the file as it is')
    expect(labels(target)).toEqual(['Dismiss'])
  })

  it('says it’s about permissions, not another app, off Windows', async () => {
    withPlatform('macos')
    const target = await mountNotice(added('webdav_certificates', 'blocked'))
    expect(target.textContent).toContain('Cmdr isn’t allowed to write to the file.')
  })
})
