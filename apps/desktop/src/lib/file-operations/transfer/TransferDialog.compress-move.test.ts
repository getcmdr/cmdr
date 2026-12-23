/**
 * "Move into the archive" in the Compress dialog.
 *
 * Off by default and always in sight in the "To" card, under the junk-files
 * row (never folded under Options: it decides whether the originals stay). Ticked, the one confirm payload carries
 * `compressMovesSources: true`; unticked, or for any other operation, it
 * carries nothing. The caption says where the originals go: the trash, or a
 * delete Cmdr asks about first where the source has none.
 */

import { describe, it, expect, vi } from 'vitest'
import {
  confirmButton,
  clickToggle,
  flushMicrotasks,
  mountDialog,
  settingOverrides,
  settleExistsCheck,
  type ConfirmFn,
} from './test-transfer-dialog-harness'

async function mountCompress(opts: { onConfirm?: ConfirmFn; sourceVolumeId?: string; sourceFolderPath?: string }) {
  const target = mountDialog({ operationType: 'compress', ...opts })
  await settleExistsCheck()
  await flushMicrotasks()
  return target
}

function moveBox(target: HTMLElement): HTMLInputElement | null {
  return target.querySelector<HTMLInputElement>('.compress-move input[type="checkbox"]')
}

async function tickMove(target: HTMLElement): Promise<void> {
  const box = moveBox(target)
  if (!box) throw new Error('move checkbox not rendered')
  box.click()
  await flushMicrotasks()
}

/** The compress section slides in and out; its teardown must land inside the test. */
async function settleSlide(): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, 600))
}

function caption(target: HTMLElement): string {
  return target.querySelector('.compress-move-caption')?.textContent ?? ''
}

describe('TransferDialog: move into the archive', () => {
  it('shows the choice without folding the options open, unticked', async () => {
    const target = await mountCompress({})
    expect(moveBox(target)).not.toBeNull()
    expect(moveBox(target)?.checked).toBe(false)
    expect(target.querySelector('#compress-options')).toBeNull()
  })

  it('sits in the "To" card under the junk-files row, and nothing of it under the estimate', async () => {
    const target = await mountCompress({})
    const row = target.querySelector('.compress-move')
    const group = target.querySelector('.what-happens')
    expect(group?.firstElementChild?.classList.contains('os-junk-row')).toBe(true)
    expect(row && group?.contains(row)).toBe(true)
    expect(target.querySelector('.compress-extras .compress-move')).toBeNull()
  })

  it('takes no room for its caption until ticked', async () => {
    const target = await mountCompress({})
    expect(target.querySelector('.compress-move-caption')).toBeNull()
    await tickMove(target)
    expect(caption(target)).not.toBe('')
  })

  it('sends no move flag for an unticked compress', async () => {
    const onConfirm = vi.fn<ConfirmFn>()
    const target = await mountCompress({ onConfirm })
    confirmButton(target).click()
    await flushMicrotasks()
    expect(onConfirm).toHaveBeenCalledOnce()
    expect(onConfirm.mock.calls[0][0]).not.toHaveProperty('compressMovesSources')
  })

  it('sends the move flag once ticked', async () => {
    const onConfirm = vi.fn<ConfirmFn>()
    const target = await mountCompress({ onConfirm })
    await tickMove(target)
    confirmButton(target).click()
    await flushMicrotasks()
    expect(onConfirm.mock.calls[0][0]).toMatchObject({ operationType: 'compress', compressMovesSources: true })
  })

  it('forgets the choice when the person switches to Copy, so a later Compress starts unticked', async () => {
    const onConfirm = vi.fn<ConfirmFn>()
    const target = await mountCompress({ onConfirm })
    await tickMove(target)
    clickToggle(target, 'Copy')
    await flushMicrotasks()
    // Let the section's slide-out finish, or its teardown lands after the test.
    await settleSlide()
    clickToggle(target, 'Compress')
    await flushMicrotasks()
    await settleSlide()
    expect(moveBox(target)?.checked).toBe(false)
    confirmButton(target).click()
    await flushMicrotasks()
    expect(onConfirm.mock.calls[0][0]).not.toHaveProperty('compressMovesSources')
  })

  it('never sends the flag for a copy, whatever was ticked before', async () => {
    const onConfirm = vi.fn<ConfirmFn>()
    const target = await mountCompress({ onConfirm })
    await tickMove(target)
    clickToggle(target, 'Copy')
    await flushMicrotasks()
    await settleSlide()
    confirmButton(target).click()
    await flushMicrotasks()
    expect(onConfirm.mock.calls[0][0]).not.toHaveProperty('compressMovesSources')
  })

  it.each([
    ['a tar', '/Users/test/backup.tar/docs'],
    ['a 7z', '/Users/test/backup.7z'],
  ])('offers no move out of %s, which gives nothing up', async (_what, sourceFolderPath) => {
    const target = await mountCompress({ sourceFolderPath })
    expect(moveBox(target)).toBeNull()
  })

  it('offers no move out of a drive mounted read-only', async () => {
    const target = await mountCompress({ sourceVolumeId: 'read-only-disk', sourceFolderPath: '/Volumes/Installer' })
    expect(moveBox(target)).toBeNull()
  })

  it('still offers the move out of a zip, which Cmdr can edit', async () => {
    const target = await mountCompress({ sourceFolderPath: '/Users/test/box.zip/docs' })
    expect(moveBox(target)).not.toBeNull()
  })

  it('says the originals go to the trash where the source has one', async () => {
    const target = await mountCompress({})
    await tickMove(target)
    expect(caption(target)).toContain('the originals go to the trash')
  })

  it('says Cmdr asks before deleting where the source has no trash', async () => {
    const target = await mountCompress({
      sourceVolumeId: 'mtp-336592896:65538',
      sourceFolderPath: '/mtp-20-5/65538/DCIM',
    })
    await tickMove(target)
    expect(caption(target)).toContain('Cmdr asks before deleting the originals for good')
  })

  it('says Cmdr asks before deleting when the trash is turned off in Settings', async () => {
    settingOverrides.set('fileOperations.useTrash', false)
    const target = await mountCompress({})
    await tickMove(target)
    expect(caption(target)).toContain('Cmdr asks before deleting the originals for good')
  })
})
