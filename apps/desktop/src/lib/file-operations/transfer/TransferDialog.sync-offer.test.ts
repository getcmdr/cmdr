/** The copy dialog's way out into Synchronize folders, for a copy that merges into what's there. */

import { afterEach, describe, expect, it, vi } from 'vitest'
import { closeSyncDialog, syncDialogState } from '#lib/sync/sync-trigger.svelte.js'
import {
  clickToggle,
  destinationWriteAccessMock,
  flushMicrotasks,
  makeConflict,
  mountDialog,
  pathInput,
  scanVolumeForConflictsMock,
  settleExistsCheck,
  type ConfirmFn,
} from './test-transfer-dialog-harness'

const merge = makeConflict({ sourceIsDirectory: true, destIsDirectory: true })

const offer = (target: HTMLElement) =>
  [...target.querySelectorAll<HTMLButtonElement>('button')].find((b) => b.textContent.includes('Synchronize instead'))

async function mountMerging(opts: Parameters<typeof mountDialog>[0] = {}) {
  scanVolumeForConflictsMock.mockResolvedValue([merge])
  const target = mountDialog({ isWholeFolder: true, destinationPath: '/Users/other', ...opts })
  await settleExistsCheck()
  return target
}

afterEach(() => {
  closeSyncDialog()
})

describe('the Synchronize folders offer', () => {
  it('closes the copy, starts nothing, and opens the sync on the two folders', async () => {
    const onCancel = vi.fn(() => {
      expect(syncDialogState.request, 'the copy dialog goes first').toBeNull()
    })
    const onConfirm = vi.fn<ConfirmFn>()
    const target = await mountMerging({ onCancel, onConfirm })

    offer(target)?.click()
    await flushMicrotasks()

    expect(onCancel).toHaveBeenCalledOnce()
    expect(onConfirm).not.toHaveBeenCalled()
    expect(syncDialogState.request).toMatchObject({
      left: { volumeId: 'root', path: '/Users/test' },
      right: { volumeId: 'root', path: '/Users/other' },
      mode: 'mirrorRight',
      initiator: 'user',
    })
  })

  it('goes by the destination as edited', async () => {
    const target = await mountMerging()
    const input = pathInput(target)
    input.value = '/srv/www'
    input.dispatchEvent(new Event('input', { bubbles: true }))
    await vi.waitFor(() => {
      expect(scanVolumeForConflictsMock).toHaveBeenLastCalledWith(expect.objectContaining({ destPath: '/srv/www' }))
      expect(offer(target)).toBeDefined()
    })
    offer(target)?.click()
    await flushMicrotasks()
    expect(syncDialogState.request?.right.path).toBe('/srv/www')
  })

  it('is a focus stop, and Return on it never starts the copy', async () => {
    const onConfirm = vi.fn<ConfirmFn>()
    const target = await mountMerging({ onConfirm })
    const button = offer(target)
    button?.focus()
    expect(document.activeElement).toBe(button)
    button?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))
    await flushMicrotasks()
    expect(onConfirm).not.toHaveBeenCalled()
  })

  it('goes away for a move, and comes back for a copy', async () => {
    const target = await mountMerging()
    clickToggle(target, 'Move')
    await flushMicrotasks()
    expect(offer(target)).toBeUndefined()
    clickToggle(target, 'Copy')
    await vi.waitFor(() => {
      expect(offer(target)).toBeDefined()
    })
  })

  it('stays away for part of a folder, and where nothing can be written', async () => {
    expect(offer(await mountMerging({ isWholeFolder: false }))).toBeUndefined()
    destinationWriteAccessMock.mockResolvedValue({ kind: 'unwritable', reason: 'noPermission' })
    expect(offer(await mountMerging())).toBeUndefined()
  })
})
