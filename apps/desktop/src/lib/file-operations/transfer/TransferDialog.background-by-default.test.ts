/**
 * The copy / move / compress / extract dialog with "Run file operations in the background" on
 * (#1631): Enter and the main button start with no progress dialog, F2 and the button that carries
 * it show one. Off is `TransferDialog.background.test.ts`.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { TransferConfirmPayload, TransferConfirmer } from '#lib/file-explorer/pane/dialogs/dialog-props.js'
import {
  destinationExistsMock,
  flushMicrotasks,
  mountDialog,
  settingOverrides,
  settleExistsCheck,
  type ConfirmFn,
} from './test-transfer-dialog-harness'

vi.mock('#lib/file-operations/queue/main-window-operations.svelte.js', () => ({
  getMainWindowOperationRows: () => [],
}))

beforeEach(() => {
  settingOverrides.set('fileOperations.runInBackground', true)
})

afterEach(() => {
  // The key comes up, so no test inherits the last one's swallowed repeats.
  window.dispatchEvent(new Event('blur'))
})

type DialogProps = NonNullable<Parameters<typeof mountDialog>[0]>

function pressKey(target: HTMLElement, key: string): void {
  target
    .querySelector<HTMLElement>('.modal-overlay')
    ?.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true }))
}

function f2Button(target: HTMLElement): HTMLButtonElement {
  const button = target.querySelector<HTMLButtonElement>('button[aria-keyshortcuts~="F2"]')
  if (!button) throw new Error('no F2 button')
  return button
}

function mainButton(target: HTMLElement): HTMLButtonElement {
  const button = target.querySelector<HTMLButtonElement>('button.btn-primary')
  if (!button) throw new Error('no main button')
  return button
}

function wordOf(button: HTMLButtonElement): string {
  const copy = button.cloneNode(true) as HTMLElement
  copy.querySelectorAll('kbd').forEach((chip) => {
    chip.remove()
  })
  return copy.textContent.trim()
}

/** What the dialog confirms with after `press`. */
async function confirmBy(
  press: (target: HTMLElement) => void,
  props: DialogProps = {},
): Promise<TransferConfirmPayload> {
  const onConfirm = vi.fn<ConfirmFn>()
  document.body.innerHTML = ''
  const target = mountDialog({ ...props, onConfirm })
  await flushMicrotasks()
  press(target)
  await flushMicrotasks()
  expect(onConfirm).toHaveBeenCalledOnce()
  return onConfirm.mock.calls[0][0]
}

describe.each(['copy', 'move'] as const)('a %s with the background as the default', (operationType) => {
  it('starts in the background on Enter and on the main button', async () => {
    expect(
      (
        await confirmBy(
          (t) => {
            pressKey(t, 'Enter')
          },
          { operationType },
        )
      ).startInBackground,
    ).toBe(true)
    expect(
      (
        await confirmBy(
          (t) => {
            mainButton(t).click()
          },
          { operationType },
        )
      ).startInBackground,
    ).toBe(true)
  })

  it('shows its progress on F2 and on the other button', async () => {
    expect(
      (
        await confirmBy(
          (t) => {
            pressKey(t, 'F2')
          },
          { operationType },
        )
      ).startInBackground,
    ).toBeUndefined()
    expect(
      (
        await confirmBy(
          (t) => {
            f2Button(t).click()
          },
          { operationType },
        )
      ).startInBackground,
    ).toBeUndefined()
  })
})

describe('the dialog with the background as the default', () => {
  it('keeps the main button’s verb and calls the other one "Show progress", F2 still on it', async () => {
    const target = mountDialog()
    await flushMicrotasks()

    expect(wordOf(mainButton(target))).toBe('Copy')
    expect(wordOf(f2Button(target))).toBe('Show progress')
    expect(f2Button(target).querySelector('kbd')?.textContent.trim()).toBe('F2')
    expect(f2Button(target).getAttribute('aria-label')).toBeNull()
  })

  it('goes by the archives alone: one of them, picked with another file, starts like a copy', async () => {
    destinationExistsMock.mockImplementation(({ path }) =>
      Promise.resolve({ data: path === '/Users/test/dest', timedOut: false }),
    )
    const target = mountDialog({
      operationType: 'extract',
      extractable: { archives: [{ path: '/Users/test/one.zip', name: 'one.zip' }], skipped: 1 },
      sourcePaths: ['/Users/test/one.zip', '/Users/test/notes.txt'],
    })
    await flushMicrotasks()

    expect(wordOf(f2Button(target))).toBe('Show progress')
  })

  it('sends "Only some files" along (#707), typed right before Enter', async () => {
    const onConfirm = vi.fn<ConfirmFn>()
    const target = mountDialog({ onConfirm })
    await flushMicrotasks()
    target.querySelector<HTMLButtonElement>('.copy-filter .disclosure')?.click()
    await flushMicrotasks()
    const field = target.querySelector<HTMLInputElement>('#copy-filter-field')
    if (!field) throw new Error('no filter field')
    field.value = '*.jpg'
    field.dispatchEvent(new Event('input', { bubbles: true }))
    field.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))
    await flushMicrotasks()

    expect(onConfirm).toHaveBeenCalledOnce()
    expect(onConfirm.mock.calls[0][0]).toMatchObject({ startInBackground: true, onlyFiles: { include: ['*.jpg'] } })
  })

  it('keeps the usual two buttons for several archives, which always run in the background', async () => {
    const archives = ['one.zip', 'two.7z'].map((name) => ({ path: `/Users/test/${name}`, name }))
    const props: DialogProps = {
      operationType: 'extract',
      extractable: { archives, skipped: 0 },
      sourcePaths: archives.map(({ path }) => path),
    }
    destinationExistsMock.mockImplementation(({ path }) =>
      Promise.resolve({ data: path === '/Users/test/dest', timedOut: false }),
    )
    const target = mountDialog(props)
    await flushMicrotasks()

    expect(wordOf(f2Button(target))).toBe('Background')
    expect(
      (
        await confirmBy((t) => {
          pressKey(t, 'F2')
        }, props)
      ).startInBackground,
    ).toBe(true)
  })

  it('reads a key typed ahead of it the same way', async () => {
    const onEnter = vi.fn<ConfirmFn>()
    mountDialog({ onConfirm: onEnter, queuedKey: 'Enter' })
    const onF2 = vi.fn<ConfirmFn>()
    mountDialog({ onConfirm: onF2, queuedKey: 'F2' })
    await settleExistsCheck()
    await flushMicrotasks()

    expect(onEnter.mock.calls[0][0].startInBackground).toBe(true)
    expect(onF2.mock.calls[0][0].startInBackground).toBeUndefined()
  })

  it('leaves an MCP confirm to say itself how it starts', async () => {
    const pressAs = async (options: Parameters<TransferConfirmer>[1]) => {
      const captured: { press: TransferConfirmer | null } = { press: null }
      const onConfirm = vi.fn<ConfirmFn>()
      mountDialog({
        onConfirm,
        registerConfirmer: (confirm) => {
          captured.press = confirm
          return () => {}
        },
      })
      await flushMicrotasks()
      void captured.press?.('skip', options)
      await flushMicrotasks()
      return onConfirm.mock.calls[0][0].startInBackground
    }

    expect(await pressAs({ mcpRequestId: 'req-1' })).toBeUndefined()
    expect(await pressAs({ mcpRequestId: 'req-2', startInBackground: true })).toBe(true)
  })

  it('swallows the second half of a double-click on the main button, so it never opens the row beneath', async () => {
    const target = mountDialog()
    await flushMicrotasks()
    const onRow = vi.fn()
    const kinds = ['mousedown', 'click', 'dblclick'] as const
    kinds.forEach((kind) => {
      document.body.addEventListener(kind, onRow)
    })
    const press = (detail: number) => {
      ;[...kinds.slice(0, 2), ...(detail === 2 ? kinds.slice(2) : [])].forEach((kind) => {
        document.body.dispatchEvent(new MouseEvent(kind, { detail, bubbles: true }))
      })
    }
    try {
      // On the button itself, out of `onRow`'s sight: the dialog is gone before the second press lands.
      mainButton(target).dispatchEvent(new MouseEvent('click', { detail: 1 }))
      press(2)
      expect(onRow).not.toHaveBeenCalled()

      press(1)
      press(2)
      expect(onRow, 'a fresh double-click works again').toHaveBeenCalledTimes(5)
    } finally {
      kinds.forEach((kind) => {
        document.body.removeEventListener(kind, onRow)
      })
    }
  })

  it.each([
    ['the main button pressed by Enter, as on Windows and Linux', {}],
    [
      'several archives, which always start in the background',
      {
        operationType: 'extract',
        extractable: {
          archives: ['one.zip', 'two.7z'].map((name) => ({ path: `/Users/test/${name}`, name })),
          skipped: 0,
        },
        sourcePaths: ['/Users/test/one.zip', '/Users/test/two.7z'],
      },
    ],
  ] satisfies [string, DialogProps][])('swallows a held Enter’s auto-repeat after %s', async (_what, props) => {
    destinationExistsMock.mockImplementation(({ path }) =>
      Promise.resolve({ data: path === '/Users/test/dest', timedOut: false }),
    )
    const target = mountDialog(props)
    await flushMicrotasks()
    const globalOpen = vi.fn()
    document.body.addEventListener('keydown', globalOpen)
    try {
      mainButton(target).click()
      document.body.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', repeat: true, bubbles: true }))
      expect(globalOpen).not.toHaveBeenCalled()
    } finally {
      document.body.dispatchEvent(new KeyboardEvent('keyup', { key: 'Enter', bubbles: true }))
      document.body.removeEventListener('keydown', globalOpen)
    }
  })

  it('swallows a held Enter’s auto-repeat, so it never opens the cursor’s file', async () => {
    const target = mountDialog()
    await flushMicrotasks()
    const globalOpen = vi.fn()
    const onGlobalKeydown = (event: KeyboardEvent): void => {
      if (event.key === 'Enter') globalOpen()
    }
    window.addEventListener('keydown', onGlobalKeydown)
    try {
      pressKey(target, 'Enter')
      document.body.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', repeat: true, bubbles: true }))
      expect(globalOpen).not.toHaveBeenCalled()

      document.body.dispatchEvent(new KeyboardEvent('keyup', { key: 'Enter', bubbles: true }))
      document.body.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))
      expect(globalOpen, 'a fresh press opens again').toHaveBeenCalledOnce()
    } finally {
      window.removeEventListener('keydown', onGlobalKeydown)
    }
  })
})
