/**
 * The dialog's Extract mode: when it's offered, what each archive's row says, and what a confirm
 * hands over. The looks inside run one at a time and never hold a confirm up.
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { tick } from 'svelte'
import {
  READY,
  clickToggle,
  confirmButton,
  deferred,
  destinationExistsMock,
  destinationWriteAccessMock,
  examineArchiveMock,
  flushMicrotasks,
  mountDialog,
  pathInput,
  radioGroup,
  scanVolumeForConflictsMock,
  setSettingSpy,
  startScanPreviewMock,
  type ConfirmFn,
} from './test-transfer-dialog-harness'
import type { ArchiveExamination } from '#lib/ipc/bindings.js'
import type { TransferConfirmer } from '#lib/file-explorer/pane/dialogs/dialog-props.js'
import type { ExtractableRows } from './extract-types'
import { resetShortcut, setShortcut } from '#lib/shortcuts/index.js'

const LEAVES_ONE_OUT: ArchiveExamination = {
  kind: 'ready',
  folder: 'photos',
  hasOwnFolder: true,
  files: 12,
  bytes: null,
  leftOut: 1,
}
const pick = (skipped: number, ...names: string[]): ExtractableRows => ({
  archives: names.map((name) => ({ path: `/Users/test/${name}`, name })),
  skipped,
})
const ONE = pick(0, 'one.zip')
const TWO = pick(2, 'one.zip', 'two.7z')

type Opts = Parameters<typeof mountDialog>[0]

async function open(extractable: ExtractableRows | undefined, opts: Opts = {}): Promise<HTMLElement> {
  // Nothing at the destination is taken, and the folder itself exists.
  destinationExistsMock.mockImplementation(({ path }) =>
    Promise.resolve({ data: path === '/Users/test/dest', timedOut: false }),
  )
  const picked = extractable?.archives.map(({ path }) => path) ?? ['/Users/test/notes.txt']
  const rest = Array.from({ length: extractable?.skipped ?? 0 }, (_, i) => `/Users/test/other-${String(i)}.txt`)
  const sourcePaths = [...picked, ...rest]
  const target = mountDialog({
    operationType: 'extract',
    extractable,
    sourcePaths,
    fileCount: sourcePaths.length,
    folderCount: 0,
    ...opts,
  })
  await flushMicrotasks()
  return target
}

const rows = (target: HTMLElement): (string | null)[] =>
  Array.from(target.querySelectorAll('.archive'), (row) => row.getAttribute('data-outlook'))
const says = (target: HTMLElement): string[] =>
  Array.from(target.querySelectorAll('.archive-outlook'), (line) => line.textContent)
const modes = (target: HTMLElement): string[] =>
  Array.from(target.querySelectorAll('.tg-item'), (item) => item.textContent.trim())
const activeMode = (target: HTMLElement) => target.querySelector('.tg-item[data-state="on"]')?.textContent.trim()
const title = (target: HTMLElement) => target.querySelector('#dialog-title')?.textContent.trim()
const backgroundButton = (target: HTMLElement) =>
  Array.from(target.querySelectorAll<HTMLButtonElement>('.modal-footer button, footer button, button')).find((button) =>
    /Background|Queue/.test(button.textContent),
  )
function landingBox(target: HTMLElement): HTMLInputElement {
  const box = target.querySelector<HTMLInputElement>('.extract-landing input[type="checkbox"]')
  if (!box) throw new Error('no landing checkbox')
  return box
}
async function type(target: HTMLElement, text: string): Promise<void> {
  const input = pathInput(target)
  input.value = text
  input.dispatchEvent(new Event('input', { bubbles: true }))
  await tick()
}
/** Each look inside answers when the test says, in the order they were asked. */
function answerByHand() {
  const asked: { path: string; answer: (examination: ArchiveExamination) => void }[] = []
  examineArchiveMock.mockImplementation(({ archivePath }) => {
    const { promise, resolve } = deferred<ArchiveExamination>()
    asked.push({ path: archivePath, answer: resolve })
    return promise
  })
  return asked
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
  resetShortcut('file.extract')
})

describe('the Extract cell', () => {
  it('is there only when an archive is picked, whichever mode the dialog opens in', async () => {
    expect(modes(await open(undefined, { operationType: 'copy' }))).toEqual(['Copy', 'Move', 'Compress'])
    expect(modes(await open(ONE, { operationType: 'move' }))).toEqual(['Copy', 'Move', 'Compress', 'Extract'])
  })

  it('switches both ways, and reads the destination box as a folder', async () => {
    const target = await open(ONE, { operationType: 'copy' })
    expect(pathInput(target).value).toBe('/Users/test/dest/one.zip')
    expect(examineArchiveMock).not.toHaveBeenCalled()

    clickToggle(target, 'Extract')
    await flushMicrotasks()
    expect(pathInput(target).value).toBe('/Users/test/dest')
    expect(title(target)).toBe('Extract 1 archive')
    expect(confirmButton(target).textContent.trim()).toBe('Extract')
    expect(target.querySelector('.scan-stats')).toBeNull()
    expect(rows(target)).toEqual(['folder'])

    clickToggle(target, 'Move')
    await flushMicrotasks()
    expect(pathInput(target).value).toBe('/Users/test/dest/one.zip')
    expect(target.querySelector('.archive')).toBeNull()

    clickToggle(target, 'Extract')
    clickToggle(target, 'Compress')
    await flushMicrotasks()
    expect(pathInput(target).value).toBe('/Users/test/dest/one.zip.zip')
  })

  it('answers the command’s key, and only with an archive picked', async () => {
    setShortcut('file.extract', 0, 'F9')
    const press = async (target: HTMLElement) => {
      pathInput(target).dispatchEvent(
        new KeyboardEvent('keydown', { key: 'F9', code: 'F9', bubbles: true, cancelable: true }),
      )
      await flushMicrotasks()
    }
    const offered = await open(ONE, { operationType: 'copy' })
    await press(offered)
    expect(activeMode(offered)).toBe('Extract')

    const without = await open(undefined, { operationType: 'copy' })
    await press(without)
    expect(activeMode(without)).toBe('Copy')
  })

  it('scans nothing and checks no conflicts', async () => {
    await open(TWO)
    expect(startScanPreviewMock).not.toHaveBeenCalled()
    expect(scanVolumeForConflictsMock).not.toHaveBeenCalled()
  })
})

describe('looking inside', () => {
  it('asks one archive at a time', async () => {
    const asked = answerByHand()
    const target = await open(TWO)
    expect(asked.map(({ path }) => path)).toEqual(['/Users/test/one.zip'])
    expect(rows(target)).toEqual(['checking', 'checking'])
    expect(target.textContent).toContain('Still checking what’s inside. You can start now.')

    asked[0].answer(READY)
    await flushMicrotasks()
    expect(asked.map(({ path }) => path)).toEqual(['/Users/test/one.zip', '/Users/test/two.7z'])
    expect(rows(target)).toEqual(['folder', 'checking'])

    asked[1].answer({ kind: 'locked' })
    await flushMicrotasks()
    expect(rows(target)).toEqual(['folder', 'locked'])
    expect(target.textContent).not.toContain('Still checking')
  })

  it('stops asking once the mode changes, keeps the answers, and goes on when it’s back', async () => {
    const asked = answerByHand()
    const target = await open(TWO)
    clickToggle(target, 'Copy')
    await flushMicrotasks()
    asked[0].answer(READY)
    await flushMicrotasks()
    expect(asked).toHaveLength(1)

    clickToggle(target, 'Extract')
    await flushMicrotasks()
    expect(asked.map(({ path }) => path)).toEqual(['/Users/test/one.zip', '/Users/test/two.7z'])
    expect(rows(target)).toEqual(['folder', 'checking'])
  })

  it('never asks about two at once, however fast the mode flips', async () => {
    const asked = answerByHand()
    const target = await open(TWO)
    clickToggle(target, 'Copy')
    await tick()
    clickToggle(target, 'Extract')
    await flushMicrotasks()
    expect(asked).toHaveLength(1)
    asked[0].answer(READY)
    await flushMicrotasks()
    expect(asked).toHaveLength(2)
  })

  it('stops asking when the dialog closes', async () => {
    const asked = answerByHand()
    const { mount, unmount } = await import('svelte')
    const { default: TransferDialog } = await import('./TransferDialog.svelte')
    const dialog = mount(TransferDialog, {
      target: document.body,
      props: {
        operationType: 'extract',
        extractable: TWO,
        sourcePaths: TWO.archives.map(({ path }) => path),
        destinationPath: '/Users/test/dest',
        currentVolumeId: 'root',
        fileCount: 2,
        folderCount: 0,
        sourceFolderPath: '/Users/test',
        sourceVolumeId: 'root',
        destVolumeId: 'root',
        onConfirm: () => {},
        onCancel: () => {},
      },
    })
    await flushMicrotasks()
    expect(asked).toHaveLength(1)
    await unmount(dialog)
    asked[0].answer(READY)
    await flushMicrotasks()
    expect(asked).toHaveLength(1)
  })

  it('says what each finding means', async () => {
    const found: ArchiveExamination[] = [
      LEAVES_ONE_OUT,
      { kind: 'locked' },
      { kind: 'unreadable' },
      { kind: 'empty' },
      { kind: 'notAnArchive' },
      { kind: 'unknown' },
    ]
    for (const examination of found) examineArchiveMock.mockResolvedValueOnce(examination)
    examineArchiveMock.mockRejectedValueOnce(new Error('no answer'))
    const target = await open(pick(0, 'a.zip', 'b.zip', 'c.zip', 'd.zip', 'e.zip', 'f.zip', 'g.zip'))
    expect(says(target)).toEqual([
      'Goes into “photos”',
      '1 item in it can’t be extracted, so it stays in the archive',
      'Locked. Cmdr asks for the password when extracting starts.',
      'Cmdr couldn’t read it. It may be damaged, but you can still try.',
      'Empty, so Cmdr skips it',
      'What’s inside isn’t an archive, so Cmdr skips it',
      'Decided when extracting starts',
      'Decided when extracting starts',
    ])
  })

  it('says how many picked items are left out', async () => {
    expect((await open(TWO)).querySelector('[data-extract-skipped]')?.textContent.trim()).toBe(
      '2 selected items aren’t archives, so Cmdr leaves them out.',
    )
    expect((await open(ONE)).querySelector('[data-extract-skipped]')).toBeNull()
  })
})

describe('a folder name that’s taken', () => {
  it('says so, and asks again where the box moves to, once the typing pauses', async () => {
    const target = await open(ONE)
    destinationExistsMock.mockClear()
    destinationExistsMock.mockImplementation(({ path }) =>
      Promise.resolve({ data: path === '/Users/test/other/photos', timedOut: false }),
    )
    expect(says(target)).toEqual(['Goes into “photos”'])

    await type(target, '/Users/test/oth')
    await type(target, '/Users/test/other')
    await vi.waitFor(() => {
      expect(says(target)).toEqual(['“photos” is already there, so the folder gets the next free name'])
    })
    const asked = destinationExistsMock.mock.calls.map(([{ path }]) => path)
    expect(asked.filter((path) => path.endsWith('/photos'))).toEqual(['/Users/test/other/photos'])
  })

  it('counts an earlier archive’s folder of the same name as taken', async () => {
    const target = await open(TWO)
    expect(says(target)).toEqual([
      'Goes into “photos”',
      '“photos” is already there, so the folder gets the next free name',
    ])
  })
})

describe('where it lands', () => {
  it('starts in folders of their own, where there’s no conflict to choose for', async () => {
    const target = await open(TWO)
    expect(landingBox(target).checked).toBe(true)
    expect(target.textContent).toContain('Put each archive in its own folder')
    expect(radioGroup(target)).toBeNull()
    expect((await open(ONE)).textContent).toContain('Put it in its own folder')
  })

  it('offers the conflict policy once they land loose, and sends the choice', async () => {
    const onConfirm = vi.fn<ConfirmFn>()
    const target = await open(ONE, { onConfirm })
    landingBox(target).click()
    await flushMicrotasks()
    expect(says(target)).toEqual(['Goes straight into the destination folder'])
    expect(target.textContent).toContain('If an item with the same name already exists:')
    const skip = Array.from(radioGroup(target)?.querySelectorAll('label') ?? []).find(
      (label) => label.textContent.trim() === 'Skip',
    )
    skip?.click()
    await flushMicrotasks()
    confirmButton(target).click()
    await flushMicrotasks()
    expect(onConfirm).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({
        conflictResolution: 'skip',
        extract: { archivePaths: ['/Users/test/one.zip'], landing: 'loose' },
      }),
    )
  })

  it('never lets a remembered policy decide where nobody saw it', async () => {
    const onConfirm = vi.fn<ConfirmFn>()
    const target = await open(ONE, { onConfirm, presetOnConflict: 'overwrite_all' })
    confirmButton(target).click()
    await flushMicrotasks()
    expect(onConfirm.mock.calls[0][0].conflictResolution).toBe('stop')
    expect(setSettingSpy).not.toHaveBeenCalled()
  })
})

describe('the confirm', () => {
  it('works at once, with the look inside still running, and starts a copy with the extract facts', async () => {
    answerByHand()
    const onConfirm = vi.fn<ConfirmFn>()
    const target = await open(TWO, { onConfirm })
    pathInput(target).dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))
    await flushMicrotasks()
    expect(onConfirm).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({
        operationType: 'copy',
        destination: '/Users/test/dest',
        destinationName: undefined,
        previewId: null,
        preKnownConflicts: [],
        conflictResolution: 'stop',
        extract: { archivePaths: ['/Users/test/one.zip', '/Users/test/two.7z'], landing: 'ownFolder' },
      }),
    )
  })

  it('leaves out the ones known to hold nothing', async () => {
    examineArchiveMock.mockResolvedValueOnce({ kind: 'empty' })
    const onConfirm = vi.fn<ConfirmFn>()
    const target = await open(TWO, { onConfirm })
    confirmButton(target).click()
    await flushMicrotasks()
    expect(onConfirm.mock.calls[0][0].extract?.archivePaths).toEqual(['/Users/test/two.7z'])
  })

  it('is off, with the reason, when none can be extracted, for an agent’s confirm too', async () => {
    examineArchiveMock.mockResolvedValueOnce({ kind: 'empty' }).mockResolvedValueOnce({ kind: 'notAnArchive' })
    const onConfirm = vi.fn<ConfirmFn>()
    let confirm: TransferConfirmer | undefined
    const target = await open(TWO, {
      onConfirm,
      registerConfirmer: (own) => {
        confirm = own
        return () => {}
      },
    })
    expect(target.textContent).toContain('There’s nothing to extract from these archives.')
    expect(confirmButton(target).disabled).toBe(true)
    expect(backgroundButton(target)?.disabled).toBe(true)
    pathInput(target).dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))
    expect(await confirm?.('stop', {})).toBe('notStarted')
    await flushMicrotasks()
    expect(onConfirm).not.toHaveBeenCalled()

    // The other modes still work on the same rows.
    clickToggle(target, 'Copy')
    await flushMicrotasks()
    expect(confirmButton(target).disabled).toBe(false)
  })

  it('copies the archives themselves after a switch back to Copy, with no extract facts', async () => {
    const onConfirm = vi.fn<ConfirmFn>()
    const target = await open(TWO, { onConfirm })
    clickToggle(target, 'Copy')
    await flushMicrotasks()
    confirmButton(target).click()
    await flushMicrotasks()
    expect(onConfirm.mock.calls[0][0].extract).toBeUndefined()
    expect(onConfirm.mock.calls[0][0].previewId).not.toBeNull()
  })
})

describe('the destination', () => {
  it('may be the folder the archives are in', async () => {
    const target = await open(TWO, { destinationPath: '/Users/test' })
    expect(target.querySelector('#transfer-path-error')).toBeNull()
    expect(confirmButton(target).disabled).toBe(false)
  })

  it('can’t be inside one of the archives', async () => {
    const target = await open(ONE)
    await type(target, '/Users/test/one.zip/inner')
    await flushMicrotasks()
    expect(target.querySelector('#transfer-path-error')?.textContent).toBe('An archive can’t be extracted into itself.')
  })

  it('shows the read-only notice, like any transfer', async () => {
    destinationWriteAccessMock.mockResolvedValue({ kind: 'unwritable', reason: 'readOnlyFilesystem' })
    const target = await open(ONE)
    await vi.waitFor(() => {
      expect(target.querySelector('#transfer-path-refusal')).not.toBeNull()
    })
    expect(confirmButton(target).disabled).toBe(true)
  })

  it('says a folder that isn’t there yet gets made', async () => {
    const target = await open(ONE)
    await type(target, '/Users/test/fresh')
    await vi.waitFor(() => {
      expect(target.querySelector('#transfer-path-warning')?.textContent).toBe(
        'This folder doesn’t exist yet. Cmdr will create it when it extracts.',
      )
    })
  })
})
