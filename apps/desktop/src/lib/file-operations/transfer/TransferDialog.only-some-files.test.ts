/**
 * "Only some files" in the copy dialog (#707), through the component: which modes show the row, that
 * the filter reaches the scan, the conflict check, and the confirm, that a confirm never runs on a
 * filter or a preview the field has moved past, and that a filter nothing matches starts nothing.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { tick } from 'svelte'
import type { TransferConfirmer } from '#lib/file-explorer/pane/dialogs/dialog-props.js'
import { COPY_FILTER_DEBOUNCE_MS } from './copy-filter.svelte'
import {
  MINTED_ID,
  cancelScanPreviewMock,
  clickToggle,
  confirmButton,
  deferred,
  flushMicrotasks,
  makeConflict,
  mountDialog,
  pathInput,
  scanCompleteCb,
  scanVolumeForConflictsMock,
  startScanPreviewMock,
  type ConfirmFn,
} from './test-transfer-dialog-harness'

const JPG = { include: ['*.jpg'], exclude: [] }

const row = (target: HTMLElement) => target.querySelector<HTMLButtonElement>('.copy-filter button[aria-expanded]')
const field = (target: HTMLElement) => target.querySelector<HTMLInputElement>('.copy-filter input')

/** Folds the row out and types into its field, without waiting for the typing to rest. */
async function typeFilter(target: HTMLElement, text: string): Promise<HTMLInputElement> {
  if (!field(target)) row(target)?.click()
  await tick()
  const input = field(target)
  if (!input) throw new Error('filter field not rendered')
  input.value = text
  input.dispatchEvent(new Event('input', { bubbles: true }))
  await tick()
  return input
}

/** Waits past the field's rest, so whatever it starts has started. */
async function rest(): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, COPY_FILTER_DEBOUNCE_MS + 50))
  await flushMicrotasks()
}

/** The filter each preview was started with, in order. */
const walkedFilters = () => startScanPreviewMock.mock.calls.map((call) => call[6])

async function finishScan(counts: { files: number; dirs?: number; leftOut?: number }): Promise<void> {
  scanCompleteCb?.({
    previewId: MINTED_ID,
    filesTotal: counts.files,
    dirsTotal: counts.dirs ?? 1,
    bytesTotal: counts.files * 10,
    dedupBytesTotal: counts.files * 10,
    leftOutByFilter: counts.leftOut,
  })
  await flushMicrotasks()
}

function press(input: HTMLElement, key: string): void {
  input.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true }))
}

// No slides: a mode switched twice would cancel one mid-way, which the unit DOM throws on.
beforeEach(() => {
  const real = window.matchMedia.bind(window)
  vi.spyOn(window, 'matchMedia').mockImplementation((query) => {
    const list = real(query)
    if (query.includes('prefers-reduced-motion')) Object.defineProperty(list, 'matches', { value: true })
    return list
  })
})

afterEach(() => {
  vi.mocked(window.matchMedia).mockRestore()
})

describe('the "Only some files" row', () => {
  it('starts folded and empty, and takes every file', async () => {
    const onConfirm = vi.fn<ConfirmFn>()
    const target = mountDialog({ onConfirm })
    await flushMicrotasks()
    expect(row(target)?.textContent.trim()).toBe('Only some files…')
    expect(row(target)?.getAttribute('aria-expanded')).toBe('false')
    expect(field(target)).toBeNull()

    confirmButton(target).click()
    await flushMicrotasks()
    expect(onConfirm).toHaveBeenCalledOnce()
    expect(onConfirm.mock.calls[0][0]).not.toHaveProperty('onlyFiles')
    expect(walkedFilters()).toEqual([null])
  })

  it('hides outside a copy, and gives the text back on the way back', async () => {
    const target = mountDialog({ sourcePaths: ['/Users/test/notes.txt'], fileCount: 1, folderCount: 0 })
    await flushMicrotasks()
    await typeFilter(target, '*.jpg')
    for (const mode of ['Move', 'Compress'] as const) {
      clickToggle(target, mode)
      await flushMicrotasks()
      expect(row(target), mode).toBeNull()
    }
    clickToggle(target, 'Copy')
    await flushMicrotasks()
    expect(field(target)?.value).toBe('*.jpg')
  })

  it('hides for an extract and for a copy into a zip, and for a rename', async () => {
    const intoZip = mountDialog({ destinationPath: '/Users/test/backup.zip/inner' })
    await flushMicrotasks()
    expect(row(intoZip)).toBeNull()

    const rename = mountDialog({ operationType: 'move', newName: 'b', sourcePaths: ['/Users/test/a'] })
    await flushMicrotasks()
    expect(row(rename)).toBeNull()

    const extract = mountDialog({
      operationType: 'extract',
      sourcePaths: ['/Users/test/photos.zip'],
      extractable: { archives: [{ path: '/Users/test/photos.zip', name: 'photos.zip' }], skipped: 0 },
      fileCount: 1,
      folderCount: 0,
    })
    await flushMicrotasks()
    expect(row(extract)).toBeNull()
  })

  it('shows the patterns once folded, since they still apply', async () => {
    const onConfirm = vi.fn<ConfirmFn>()
    const target = mountDialog({ onConfirm })
    await flushMicrotasks()
    await typeFilter(target, '*.jpg')
    row(target)?.click()
    await tick()
    expect(field(target)).toBeNull()
    expect(target.querySelector('.folded-patterns')?.textContent).toBe('*.jpg')

    confirmButton(target).click()
    await flushMicrotasks()
    expect(onConfirm.mock.calls[0][0]).toMatchObject({ onlyFiles: JPG })
  })

  it('focuses the field as it folds out, and hands focus to the path when a mode takes the row away', async () => {
    const target = mountDialog()
    await flushMicrotasks()
    row(target)?.click()
    await flushMicrotasks(1)
    const input = field(target)
    expect(document.activeElement).toBe(input)
    if (input) press(input, 'F6')
    await flushMicrotasks(1)
    expect(row(target)).toBeNull()
    expect(document.activeElement).toBe(pathInput(target))
  })
})

describe('the scan and the conflict check', () => {
  it('walk again once the typing rests, and only for other patterns', async () => {
    const target = mountDialog()
    await flushMicrotasks()
    await typeFilter(target, '*.j')
    await typeFilter(target, '*.jpg')
    await flushMicrotasks()
    expect(walkedFilters(), 'still typing').toEqual([null])
    await rest()
    expect(walkedFilters()).toEqual([null, JPG])
    expect(cancelScanPreviewMock).toHaveBeenCalledTimes(1)
    expect(scanVolumeForConflictsMock.mock.calls.at(-1)?.[0].onlyFiles).toEqual(JPG)

    const checks = scanVolumeForConflictsMock.mock.calls.length
    await typeFilter(target, ' *.jpg , ')
    await rest()
    expect(walkedFilters()).toEqual([null, JPG])
    expect(scanVolumeForConflictsMock).toHaveBeenCalledTimes(checks)
  })

  it('go back to every file outside a copy', async () => {
    const target = mountDialog()
    await flushMicrotasks()
    await typeFilter(target, '*.jpg')
    await rest()
    clickToggle(target, 'Move')
    await rest()
    expect(startScanPreviewMock.mock.calls.at(-1)?.[6]).toBeNull()
    expect(scanVolumeForConflictsMock.mock.calls.at(-1)?.[0].onlyFiles).toBeNull()
  })

  it('never leave a conflict up that the filter drops', async () => {
    scanVolumeForConflictsMock.mockImplementation(({ onlyFiles }) =>
      Promise.resolve(
        onlyFiles ? [] : [makeConflict({ sourcePath: 'notes.txt', destPath: '/Users/test/dest/notes.txt' })],
      ),
    )
    const target = mountDialog()
    await vi.waitFor(() => {
      expect(target.querySelector('.conflict-policy')).not.toBeNull()
    })
    await typeFilter(target, '*.jpg')
    expect(target.querySelector('.conflict-policy')).toBeNull()
    await rest()
    expect(target.querySelector('.conflict-policy')).toBeNull()
  })
})

describe('a confirm', () => {
  it('inside the rest takes what the field says, with a preview that walked for it', async () => {
    const onConfirm = vi.fn<ConfirmFn>()
    const target = mountDialog({ onConfirm })
    await flushMicrotasks()
    const restarted = deferred<{ previewId: string }>()
    startScanPreviewMock.mockImplementationOnce(() => restarted.promise)

    const input = await typeFilter(target, '*.jpg')
    press(input, 'Enter')
    await flushMicrotasks()
    expect(walkedFilters()).toEqual([null, JPG])
    expect(cancelScanPreviewMock, 'the preview of every file is freed').toHaveBeenCalledTimes(1)
    expect(onConfirm, 'waits for the preview that belongs to the filter').not.toHaveBeenCalled()

    restarted.resolve({ previewId: MINTED_ID })
    await flushMicrotasks()
    expect(onConfirm).toHaveBeenCalledOnce()
    expect(onConfirm.mock.calls[0][0]).toMatchObject({ onlyFiles: JPG, previewId: MINTED_ID })
    await rest()
    expect(walkedFilters(), 'nothing walks after the confirm').toHaveLength(2)
  })

  it('keeps the filter when the box is pointed into a zip while the confirm waits', async () => {
    const onConfirm = vi.fn<ConfirmFn>()
    const target = mountDialog({ onConfirm })
    await flushMicrotasks()
    const restarted = deferred<{ previewId: string }>()
    startScanPreviewMock.mockImplementationOnce(() => restarted.promise)
    press(await typeFilter(target, '*.jpg'), 'Enter')
    await flushMicrotasks()

    const box = pathInput(target)
    box.value = '/Users/test/old.zip/inside'
    box.dispatchEvent(new Event('input', { bubbles: true }))
    await flushMicrotasks()
    expect(row(target), 'a copy into a zip has no filter to offer').toBeNull()
    restarted.resolve({ previewId: MINTED_ID })
    await flushMicrotasks()
    expect(onConfirm.mock.calls[0][0]).toMatchObject({ onlyFiles: JPG })
  })

  it('carries no filter once the copy became a move', async () => {
    const onConfirm = vi.fn<ConfirmFn>()
    const target = mountDialog({ onConfirm })
    await flushMicrotasks()
    await typeFilter(target, '*.jpg')
    clickToggle(target, 'Move')
    await flushMicrotasks()
    confirmButton(target).click()
    await flushMicrotasks()
    expect(onConfirm.mock.calls[0][0]).not.toHaveProperty('onlyFiles')
  })
})

describe('what the filter leaves out', () => {
  const leftOutLine = (target: HTMLElement) => target.querySelector('.left-out')?.textContent.trim()

  it('is a line under the counts, and the title counts nothing', async () => {
    const target = mountDialog({ fileCount: 1500, folderCount: 0 })
    await flushMicrotasks()
    await finishScan({ files: 1500, dirs: 0 })
    expect(leftOutLine(target)).toBeUndefined()
    expect(target.querySelector('#dialog-title')?.textContent).toBe('Copy 1,500 files')

    await typeFilter(target, '*.jpg')
    await rest()
    await finishScan({ files: 12, dirs: 0, leftOut: 1488 })
    expect(leftOutLine(target)).toBe('1,488 files left out')
    expect(target.querySelector('[data-stat="files"]')?.textContent).toContain('12')
    expect(target.querySelector('#dialog-title')?.textContent).toBe('Copy')
    expect(confirmButton(target).disabled).toBe(false)

    await typeFilter(target, '*.jpg, *.png')
    await rest()
    expect(leftOutLine(target), 'gone while the next walk counts').toBeUndefined()
    await finishScan({ files: 1499, dirs: 0, leftOut: 1 })
    expect(leftOutLine(target)).toBe('1 file left out')
  })

  it('starts nothing when that is everything: not the button, not Enter, not an MCP confirm', async () => {
    const onConfirm = vi.fn<ConfirmFn>()
    let confirmer: TransferConfirmer | undefined
    const target = mountDialog({
      onConfirm,
      registerConfirmer: (confirm) => {
        confirmer = confirm
        return () => {}
      },
    })
    await flushMicrotasks()
    const input = await typeFilter(target, '*.nope')
    await rest()
    expect(confirmButton(target).disabled, 'still counting').toBe(false)
    await finishScan({ files: 0, leftOut: 7 })

    expect(target.querySelector('[role="alert"].no-match')?.textContent.trim()).toBe(
      'No files match, so there’s nothing to copy.',
    )
    expect(input.getAttribute('aria-invalid')).toBe('true')
    expect(confirmButton(target).disabled).toBe(true)
    confirmButton(target).click()
    press(input, 'Enter')
    press(input, 'F2')
    await flushMicrotasks()
    await confirmer?.(undefined)
    await flushMicrotasks()
    expect(onConfirm).not.toHaveBeenCalled()

    // Another filter may match: the button is back before the walk for it is done.
    await typeFilter(target, '*.jpg')
    expect(target.querySelector('.no-match')).toBeNull()
    expect(confirmButton(target).disabled).toBe(false)
  })

  it('still copies empty folders the filter left nothing out of', async () => {
    const target = mountDialog({ sourcePaths: ['/Users/test/empty'], fileCount: 0, folderCount: 1 })
    await flushMicrotasks()
    await typeFilter(target, '*.jpg')
    await rest()
    await finishScan({ files: 0, dirs: 1 })
    expect(confirmButton(target).disabled).toBe(false)
    expect(target.querySelector('#dialog-title')?.textContent).toBe('Copy 1 folder')
  })
})
