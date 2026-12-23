/**
 * The archive name Cmdr suggests is a free one: `w (1).zip` when `w.zip` is taken, so replacing
 * an archive takes a typed name. The numbering is the backend's (`free_archive_path`); these
 * hold when it's asked, and that a typed name is never touched.
 */

import { describe, it, expect, vi } from 'vitest'
import { tick } from 'svelte'
import {
  cancelButton,
  clickToggle,
  confirmButton,
  deferred,
  destinationExistsMock,
  flushMicrotasks,
  freeArchivePathMock,
  mountDialog,
  openCompressOptions,
  pathInput,
  settleExistsCheck,
  type ConfirmFn,
} from './test-transfer-dialog-harness'

/** Two items from `/Users/test/w`, packed into `/Users/test/dest`: Cmdr suggests `w.zip`. */
const TWO_FROM_W = {
  sourceFolderPath: '/Users/test/w',
  sourcePaths: ['/Users/test/w/a.txt', '/Users/test/w/b.txt'],
}

const DEST = '/Users/test/dest'

/** Answers as a volume that holds `taken` does, with the engine's numbering. */
function holds(...taken: string[]): void {
  freeArchivePathMock.mockImplementation(({ path }) => {
    const dot = path.lastIndexOf('.')
    let free = path
    for (let n = 1; taken.includes(free); n++) free = `${path.slice(0, dot)} (${String(n)})${path.slice(dot)}`
    return Promise.resolve(free)
  })
  destinationExistsMock.mockImplementation(({ path }) =>
    Promise.resolve({ data: taken.includes(path), timedOut: false }),
  )
}

async function open(onConfirm?: ConfirmFn): Promise<HTMLElement> {
  const target = mountDialog({ ...TWO_FROM_W, operationType: 'compress', onConfirm })
  await settleExistsCheck()
  return target
}

/** Folds out the format choice, and waits for its slide, or its teardown lands after the test. */
async function openWithFormats(): Promise<HTMLElement> {
  const target = await open()
  await openCompressOptions(target)
  await slid()
  return target
}

const slid = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 400))

async function type(target: HTMLElement, text: string): Promise<void> {
  const input = pathInput(target)
  input.value = text
  input.dispatchEvent(new Event('input', { bubbles: true }))
  await tick()
}

const replaceWarning = (target: HTMLElement): boolean => target.textContent.includes('Cmdr will replace it')

describe('TransferDialog: a free archive name', () => {
  it('suggests a numbered name when the plain one is taken, and packs into that', async () => {
    holds(`${DEST}/w.zip`, `${DEST}/w (1).zip`)
    const onConfirm = vi.fn<ConfirmFn>()
    const target = await open(onConfirm)

    expect(pathInput(target).value).toBe(`${DEST}/w (2).zip`)
    expect(replaceWarning(target)).toBe(false)
    confirmButton(target).click()
    await flushMicrotasks()
    expect(onConfirm.mock.calls[0][0].destination).toBe(`${DEST}/w (2).zip`)
  })

  it('keeps the plain name when it is free', async () => {
    holds()
    const target = await open()
    expect(pathInput(target).value).toBe(`${DEST}/w.zip`)
  })

  it('leaves the new name selected, so typing still replaces it', async () => {
    holds(`${DEST}/w.zip`)
    const input = pathInput(await open())
    expect([input.selectionStart, input.selectionEnd]).toEqual([0, `${DEST}/w (1).zip`.length])
  })

  it('leaves a typed name alone, with the warning', async () => {
    holds(`${DEST}/w.zip`)
    const target = await open()
    await type(target, `${DEST}/w.zip`)
    await settleExistsCheck()

    expect(pathInput(target).value).toBe(`${DEST}/w.zip`)
    expect(replaceWarning(target)).toBe(true)
  })

  it('never overwrites what someone typed before the answer came', async () => {
    const answer = deferred<string | null>()
    freeArchivePathMock.mockReturnValue(answer.promise)
    const target = await open()
    await type(target, `${DEST}/mine.zip`)
    await type(target, `${DEST}/w.zip`)

    answer.resolve(`${DEST}/w (1).zip`)
    await flushMicrotasks()

    expect(pathInput(target).value).toBe(`${DEST}/w.zip`)
  })

  it('asks again for the other format, from the plain name', async () => {
    holds(`${DEST}/w.zip`)
    const target = await openWithFormats()

    clickToggle(target, '7z')
    await flushMicrotasks()
    expect(pathInput(target).value).toBe(`${DEST}/w.7z`)

    clickToggle(target, 'zip')
    await flushMicrotasks()
    expect(pathInput(target).value).toBe(`${DEST}/w (1).zip`)
  })

  it('swaps only the suffix of a typed name', async () => {
    holds(`${DEST}/mine.7z`)
    const target = await openWithFormats()
    await type(target, `${DEST}/mine.zip`)

    clickToggle(target, '7z')
    await settleExistsCheck()

    expect(pathInput(target).value).toBe(`${DEST}/mine.7z`)
    expect(replaceWarning(target)).toBe(true)
  })

  it('asks the volume picked in the dialog, from the plain name', async () => {
    holds(`${DEST}/w.zip`)
    const target = await open()
    expect(pathInput(target).value).toBe(`${DEST}/w (1).zip`)
    holds('/w.zip', '/w (1).zip')

    target.querySelector<HTMLButtonElement>('.volume-select .select-trigger')?.click()
    await flushMicrotasks()
    const phone = [...document.querySelectorAll<HTMLElement>('[role="option"]')].find((option) =>
      option.textContent.includes('Virtual Pixel 9'),
    )
    phone?.click()
    await flushMicrotasks()

    expect(freeArchivePathMock).toHaveBeenLastCalledWith({ path: '/w.zip', volumeId: 'mtp-336592896:65538' })
    expect(pathInput(target).value).toBe('/w (2).zip')
  })

  it('asks when a copy becomes a compress, and leaves the copy without a name', async () => {
    holds(`${DEST}/w.zip`)
    const target = mountDialog({ ...TWO_FROM_W, operationType: 'copy' })
    await settleExistsCheck()
    expect(freeArchivePathMock).not.toHaveBeenCalled()

    clickToggle(target, 'Compress')
    await slid()
    expect(pathInput(target).value).toBe(`${DEST}/w (1).zip`)

    clickToggle(target, 'Copy')
    await slid()
    expect(pathInput(target).value).toBe(DEST)
  })

  it('makes a quick confirm wait for the free name, once', async () => {
    const answer = deferred<string | null>()
    freeArchivePathMock.mockReturnValue(answer.promise)
    const onConfirm = vi.fn<ConfirmFn>()
    const target = await open(onConfirm)
    confirmButton(target).click()
    confirmButton(target).click()
    await flushMicrotasks()
    expect(onConfirm).not.toHaveBeenCalled()
    expect(confirmButton(target).disabled, 'the wait shows').toBe(true)

    answer.resolve(`${DEST}/w (1).zip`)
    await flushMicrotasks()

    expect(onConfirm).toHaveBeenCalledOnce()
    expect(onConfirm.mock.calls[0][0].destination).toBe(`${DEST}/w (1).zip`)
  })

  it('still cancels while a confirm waits for the free name', async () => {
    const answer = deferred<string | null>()
    freeArchivePathMock.mockReturnValue(answer.promise)
    const onConfirm = vi.fn<ConfirmFn>()
    const target = await open(onConfirm)
    confirmButton(target).click()
    await flushMicrotasks()
    cancelButton(target).click()

    answer.resolve(`${DEST}/w (1).zip`)
    await flushMicrotasks()

    expect(onConfirm).not.toHaveBeenCalled()
  })

  it('keeps the plain name and today’s warning when nothing can be said', async () => {
    for (const answer of [() => Promise.resolve(null), () => Promise.reject(new Error('test: no answer'))]) {
      holds(`${DEST}/w.zip`)
      freeArchivePathMock.mockImplementation(answer)
      const onConfirm = vi.fn<ConfirmFn>()
      const target = await open(onConfirm)

      expect(pathInput(target).value).toBe(`${DEST}/w.zip`)
      expect(replaceWarning(target)).toBe(true)
      confirmButton(target).click()
      await flushMicrotasks()
      expect(onConfirm.mock.calls[0][0].destination).toBe(`${DEST}/w.zip`)
    }
  })
})
