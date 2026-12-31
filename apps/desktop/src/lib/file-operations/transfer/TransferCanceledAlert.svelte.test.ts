/** The alert after a Cancel, and the rest it offers (#261). */

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushSync, mount, tick, unmount } from 'svelte'
import type { OperationSnapshot } from '#lib/ipc/bindings.js'
import { DECISION_KEYS_ARM_MS } from '../decision-keys'
import { keptRow } from '../partly-done/test-left-behind'
import { takeStartedRetry } from '../partly-done/started-retries'
import TransferCanceledAlert from './TransferCanceledAlert.svelte'

const hooks = vi.hoisted(() => ({
  retry: vi.fn<(id: string) => Promise<unknown>>(),
  show: vi.fn(() => Promise.resolve()),
  kept: vi.fn<(id: string) => Promise<OperationSnapshot | null>>(),
}))

vi.mock('#lib/tauri-commands/index.js', () => ({
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
  retryFailedOperation: hooks.retry,
  requestForegroundOperation: hooks.show,
  getKeptOperation: hooks.kept,
}))

const cut = vi.hoisted(() => ({ leftBy: null as string | null }))
vi.mock('./cut-rest.svelte', () => ({ leftRestOfCut: (id: string | null) => id !== null && id === cut.leftBy }))

let mounted: ReturnType<typeof mount> | null = null
let target: HTMLElement
let order: string[] = []
const onClose = vi.fn(() => {
  order.push('closed')
})

async function settle(): Promise<void> {
  flushSync()
  await vi.advanceTimersByTimeAsync(0)
  await tick()
}

async function render(operationType: 'move' | 'copy' | 'delete' = 'move'): Promise<void> {
  target = document.createElement('div')
  document.body.appendChild(target)
  mounted = mount(TransferCanceledAlert, {
    target,
    props: {
      canceled: {
        operationType,
        filesProcessed: 10,
        originalsStillInPlace: operationType === 'move' ? { count: 1, files: { moved: 10, left: 1_390 } } : null,
        deletesUnanswered: 0,
      },
      operationId: 'op-1',
      extracted: false,
      sourcePath: '/card/photos',
      destinationPath: '/disk/backup',
      names: { source: 'photos', destination: 'backup' },
      onClose,
    },
  })
  await settle()
}

const button = (name: string) =>
  [...target.querySelectorAll('button')].find((candidate) => candidate.textContent.trim().startsWith(name))
const press = (key: string, code: string) => {
  const event = new KeyboardEvent('keydown', { key, code, bubbles: true, cancelable: true })
  target.querySelector('.modal-overlay')?.dispatchEvent(event)
}
const canceled = (over: Partial<OperationSnapshot> = {}) =>
  keptRow({ status: 'cancelled', operationType: 'move', canRetry: true, ...over })

beforeEach(() => {
  vi.useFakeTimers()
  order = []
  cut.leftBy = null
  onClose.mockClear()
  hooks.retry.mockReset().mockResolvedValue({ kind: 'started', operationId: 'op-2' })
  hooks.kept.mockReset().mockResolvedValue(canceled())
  hooks.show.mockReset().mockImplementation(() => {
    order.push('shown')
    return Promise.resolve()
  })
})

afterEach(() => {
  if (mounted) void unmount(mounted)
  mounted = null
  target.remove()
  vi.useRealTimers()
})

describe('after a canceled move', () => {
  it('offers the rest, and says before the press what it does to the originals', async () => {
    await render()
    expect(hooks.kept).toHaveBeenCalledWith('op-1')
    expect(target.textContent).toContain('1,390 files are still in their old place.')
    expect(button('Move the rest')).toBeDefined()
    expect(target.textContent).toContain('removes the original only if they’re the same')
  })

  it('tells a screen reader on the button what it does to the originals', async () => {
    await render()
    const describedBy = button('Move the rest')?.getAttribute('aria-describedby') ?? ''
    expect(document.getElementById(describedBy)?.textContent).toContain('removes the original only if they’re the same')
  })

  it('starts one job however often it’s pressed, and shows it once this is closed', async () => {
    await render()
    button('Move the rest')?.click()
    button('Move the rest')?.click()
    await settle()
    expect(hooks.retry).toHaveBeenCalledTimes(1)
    expect(hooks.retry).toHaveBeenCalledWith('op-1')
    expect(order).toEqual(['closed', 'shown'])
    expect(takeStartedRetry('op-2')).toMatchObject({
      operationType: 'move',
      sourcePath: '/card/photos',
      destinationPath: '/disk/backup',
    })
  })

  it('starts nothing on OK or Return', async () => {
    await render()
    await vi.advanceTimersByTimeAsync(DECISION_KEYS_ARM_MS)
    press('Enter', 'Enter')
    expect(onClose).toHaveBeenCalledTimes(1)
    button('OK')?.click()
    expect(hooks.retry).not.toHaveBeenCalled()
  })

  it('answers R once it has been up for a moment', async () => {
    await render()
    press('r', 'KeyR')
    expect(hooks.retry).not.toHaveBeenCalled()
    await vi.advanceTimersByTimeAsync(DECISION_KEYS_ARM_MS)
    press('r', 'KeyR')
    expect(hooks.retry).toHaveBeenCalledTimes(1)
  })

  it('stays, with why, when the rest can’t start', async () => {
    hooks.retry.mockResolvedValue({ kind: 'nothingToRetry' })
    await render()
    button('Move the rest')?.click()
    await settle()
    expect(onClose).not.toHaveBeenCalled()
    expect(target.querySelector('[role="alert"]')?.textContent).not.toBe('')
  })

  it.each([
    ['the backend keeps nothing of it', null],
    ['a drive came back as another', canceled({ canRetry: false })],
  ])('is the plain alert when %s', async (_, kept) => {
    hooks.kept.mockResolvedValue(kept)
    await render()
    expect(button('Move the rest')).toBeUndefined()
    expect(target.textContent).not.toContain('goes on from here')
    expect(button('OK')).toBeDefined()
    await vi.advanceTimersByTimeAsync(DECISION_KEYS_ARM_MS)
    press('r', 'KeyR')
    expect(hooks.retry).not.toHaveBeenCalled()
  })
})

describe('after a canceled paste of cut files', () => {
  beforeEach(() => {
    cut.leftBy = 'op-1'
  })

  it('offers the button alone where it is there', async () => {
    await render()
    expect(button('Move the rest')).toBeDefined()
    expect(target.textContent).not.toContain('Paste again')
  })

  it('says that pasting again moves the rest where the button isn’t', async () => {
    hooks.kept.mockResolvedValue(null)
    await render()
    expect(button('Move the rest')).toBeUndefined()
    expect(target.textContent).toContain('Paste again to move the rest.')
  })

  it('says neither before it knows, or the sentence would flash by', async () => {
    let answer: (kept: null) => void = () => {}
    hooks.kept.mockReturnValue(
      new Promise((resolve) => {
        answer = resolve
      }),
    )
    await render()
    expect(target.textContent).not.toContain('Paste again')
    answer(null)
    await settle()
    expect(target.textContent).toContain('Paste again to move the rest.')
  })

  it('says it too when nobody can ask', async () => {
    hooks.kept.mockRejectedValue(new Error('gone'))
    await render()
    expect(target.textContent).toContain('Paste again to move the rest.')
  })
})

it('offers "Copy the rest" after a canceled copy, which removes nothing', async () => {
  hooks.kept.mockResolvedValue(canceled({ operationType: 'copy' }))
  await render('copy')
  expect(button('Copy the rest')).toBeDefined()
  expect(target.textContent).not.toContain('removes the original')
})

it('asks for no rest of a canceled delete', async () => {
  await render('delete')
  expect(hooks.kept).not.toHaveBeenCalled()
  expect(button('OK')).toBeDefined()
})
