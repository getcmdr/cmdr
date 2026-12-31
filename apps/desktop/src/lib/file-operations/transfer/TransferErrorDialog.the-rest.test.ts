/** The stop dialog of a copy or move that had got somewhere (#261): its numbers, the files behind them, and
 *  "Copy the rest", which goes through the queue's own Retry. */

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushSync, mount, tick, unmount } from 'svelte'
import type { OperationSnapshot, TransferTally } from '#lib/ipc/bindings.js'
import type { WriteOperationError } from '#lib/file-explorer/types.js'
import { ARM_QUIET_MS } from '#lib/ui/started-elsewhere-guard.js'
import { DECISION_KEYS_ARM_MS } from '../decision-keys'
import { FOUR, keptRow, tally } from '../partly-done/test-left-behind'
import { takeStartedRetry } from '../partly-done/started-retries'
import TransferErrorDialog from './TransferErrorDialog.svelte'

const hooks = vi.hoisted(() => ({
  retry: vi.fn<(id: string) => Promise<unknown>>(),
  show: vi.fn(() => Promise.resolve()),
  kept: vi.fn<(id: string) => Promise<unknown>>(),
  rows: [] as { snapshot: OperationSnapshot; progress: null }[],
}))

vi.mock('#lib/tauri-commands/index.js', () => ({
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
  retryFailedOperation: hooks.retry,
  requestForegroundOperation: hooks.show,
  getKeptOperation: hooks.kept,
}))
vi.mock('#lib/file-operations/queue/main-window-operations.svelte.js', () => ({
  getMainWindowOperationRows: () => hooks.rows,
}))

const cut = vi.hoisted(() => ({ isLeft: false }))
vi.mock('./cut-rest.svelte', () => ({ leftRestOfCut: () => cut.isLeft }))

const full: WriteOperationError = {
  type: 'destination_full',
  path: '/disk/backup',
  volumeName: 'Backup',
} as WriteOperationError
let closed = false
const onClose = vi.fn(() => {
  closed = true
})
const onRetry = vi.fn()
let mounted: ReturnType<typeof mount> | null = null
let target: HTMLElement

async function render(
  numbers: TransferTally | null,
  operationType: 'copy' | 'move' = 'copy',
  error: WriteOperationError = full,
  extracts = false,
): Promise<void> {
  target = document.createElement('div')
  document.body.appendChild(target)
  mounted = mount(TransferErrorDialog, {
    target,
    props: {
      // The app's parent drops the dialog's props the moment it closes, so a read after that throws.
      get operationType() {
        if (closed) throw new TypeError('read a prop of a closed dialog')
        return operationType
      },
      error,
      progressAtStop: {
        filesDone: 0,
        filesTotal: 0,
        bytesDone: 0,
        bytesTotal: 0,
        sourcesRemoved: null,
        sourcesLeft: null,
        tally: numbers,
      },
      stopped: {
        operationId: 'op-1',
        sourcePath: '/card/photos',
        destinationPath: '/disk/backup',
        sourceName: 'photos',
        destinationName: 'backup',
        extracts,
      },
      onClose,
      onRetry,
    },
  })
  await settle()
}

async function settle(): Promise<void> {
  flushSync()
  await vi.advanceTimersByTimeAsync(0)
  await tick()
}

const button = (name: string) =>
  [...target.querySelectorAll('button')].find((candidate) => candidate.textContent.trim().startsWith(name))
const lines = () => [...target.querySelectorAll('.tally > li .count')].map((count) => count.textContent)

const stopped = tally({ total: 3_400, done: 1_204, notTransferred: 4, notReached: 2_192 })

beforeEach(() => {
  vi.useFakeTimers()
  hooks.retry.mockReset().mockResolvedValue({ kind: 'started', operationId: 'op-2' })
  hooks.kept.mockReset().mockResolvedValue(keptRow({ status: 'failed', notTransferred: FOUR }))
  hooks.show.mockClear()
  hooks.rows = [{ snapshot: keptRow({ status: 'failed' }), progress: null }]
  onClose.mockClear()
  cut.isLeft = false
  closed = false
  onRetry.mockClear()
})

afterEach(() => {
  if (mounted) void unmount(mounted)
  mounted = null
  vi.useRealTimers()
})

describe('a pasted cut that had to stop', () => {
  beforeEach(() => {
    cut.isLeft = true
  })

  it('offers the button alone', async () => {
    await render(stopped, 'move')
    expect(button('Move the rest')).toBeDefined()
    expect(target.textContent).not.toContain('Paste again')
  })

  it('says that pasting again moves the rest where the button isn’t', async () => {
    hooks.rows = [{ snapshot: keptRow({ status: 'failed', canRetry: false }), progress: null }]
    await render(stopped, 'move')
    expect(button('Move the rest')).toBeUndefined()
    expect(target.textContent).toContain('Paste again to move the rest.')
  })
})

describe('a copy that had to stop', () => {
  it('says what became of every file, and offers the rest', async () => {
    await render(stopped)
    expect(lines()).toEqual(['1,204', '4', '2,192'])
    expect(button('Copy the rest')).toBeDefined()
    expect(button('Retry')).toBeUndefined()
  })

  it('says one shared reason once, and that a renamed folder is in one place or the other', async () => {
    const notSure = [{ path: '/card/photos/may', isFolder: true, place: '/disk/backup/may' }]
    hooks.rows = [
      { snapshot: keptRow({ status: 'failed', notTransferred: { ...FOUR, items: [], notSure } }), progress: null },
    ]
    await render(tally({ total: 9, done: 4, notTransferred: 4, notSure: 1 }), 'move')
    const said = target.querySelector('.tally')?.textContent ?? ''
    expect(said).toContain('couldn’t be moved. Still in “photos”.')
    expect(said).not.toContain('a reason of its own')
    expect(said).toContain('The connection dropped while the folder was being moved, so check where it is now.')
    expect(said).not.toContain('On the way')
  })

  it('takes the rest through the queue’s Retry, which never replaces what the job moved', async () => {
    await render(stopped)
    button('Copy the rest')?.click()
    button('Copy the rest')?.click()
    await settle()
    expect(hooks.retry).toHaveBeenCalledTimes(1)
    expect(onRetry).not.toHaveBeenCalled()
    expect(onClose).toHaveBeenCalledTimes(1)
    expect(hooks.show).toHaveBeenCalledWith('op-2')
    expect(takeStartedRetry('op-2')).toMatchObject({ names: { source: 'photos', destination: 'backup' } })
  })

  it('says "Retry" for an extract, which starts over in a new folder', async () => {
    await render(stopped, 'copy', full, true)
    expect(lines()).toEqual(['1,204', '4', '2,192'])
    expect(button('Copy the rest')).toBeUndefined()
    button('Retry')?.click()
    await settle()
    expect(hooks.retry).toHaveBeenCalledTimes(1)
    expect(onRetry).not.toHaveBeenCalled()
    // It extracts too, so its dialog and its queue row say one word.
    expect(takeStartedRetry('op-2')).toMatchObject({ extracts: true })
  })

  it('answers R with the rest and Return with Close', async () => {
    await render(stopped)
    await vi.advanceTimersByTimeAsync(ARM_QUIET_MS + DECISION_KEYS_ARM_MS)
    const press = (key: string, code: string) => {
      const event = new KeyboardEvent('keydown', { key, code, bubbles: true, cancelable: true })
      target.querySelector('.modal-overlay')?.dispatchEvent(event)
    }
    hooks.retry.mockImplementation(() => new Promise(() => {}))
    press('r', 'KeyR')
    expect(hooks.retry).toHaveBeenCalledWith('op-1')
    press('Enter', 'Enter')
    expect(onClose).toHaveBeenCalledTimes(1)
    expect(hooks.retry).toHaveBeenCalledTimes(1)
  })

  it('shows the files behind a number when asked', async () => {
    await render(stopped)
    button('Show the files')?.click()
    await settle()
    await settle()
    expect(hooks.kept).toHaveBeenCalledWith('op-1')
    expect(target.querySelector('[role="tree"]')?.textContent).toContain('No permission')
    expect(button('Hide the files')?.getAttribute('aria-expanded')).toBe('true')
  })

  it('has lines of their own for files in both places and ones nobody is sure of', async () => {
    const mixed = tally({ total: 100, done: 30, inBothPlaces: 10, notTransferred: 0, notSure: 3, notReached: 57 })
    await render(mixed, 'move')
    expect(lines()).toEqual(['30', '10', '3', '57'])
    expect(target.textContent).toContain('in both places.')
    expect(target.textContent).toContain('not sure.')
    expect(button('Move the rest')).toBeDefined()
  })

  it('stays the plain stop dialog for a job that did nothing, or an engine that stops at once', async () => {
    hooks.rows = []
    await render(null)
    expect(target.querySelector('.tally')).toBeNull()
    button('Retry')?.click()
    expect(onRetry).toHaveBeenCalledTimes(1)
    expect(hooks.retry).not.toHaveBeenCalled()
  })

  it('says that nothing moved when the backend is sure, off the event or off the kept row', async () => {
    const sentence = 'Cmdr hadn’t moved anything yet, so everything is still in its old place.'
    const none = { total: 700, done: 0, notTransferred: 0, notReached: 700 }
    const list = (nothingMoved: boolean) => ({ ...FOUR, files: 0, items: [], tally: tally({ ...none, nothingMoved }) })
    await render(tally({ ...none, nothingMoved: true }), 'move')
    expect(target.querySelector('#error-dialog-message')?.textContent).toContain(sentence)
    for (const sure of [true, false]) {
      if (mounted) await unmount(mounted)
      hooks.rows = [{ snapshot: keptRow({ status: 'failed', notTransferred: list(sure) }), progress: null }]
      await render(null, 'move')
      expect(target.textContent.includes(sentence)).toBe(sure)
    }
  })

  it('never starts the whole move again from its own props, not even while the queue is starting the rest', async () => {
    hooks.rows = [{ snapshot: keptRow({ status: 'failed', canRetry: false }), progress: null }]
    await render(stopped, 'move')
    expect(button('Retry')).toBeUndefined()
    expect(button('Move the rest')).toBeUndefined()
    await vi.advanceTimersByTimeAsync(ARM_QUIET_MS + DECISION_KEYS_ARM_MS)
    const event = new KeyboardEvent('keydown', { key: 'r', code: 'KeyR', bubbles: true, cancelable: true })
    target.querySelector('.modal-overlay')?.dispatchEvent(event)
    expect(onRetry).not.toHaveBeenCalled()
  })

  it('closes nothing and shows nothing once it was closed while the rest was starting', async () => {
    let answer: (outcome: unknown) => void = () => {}
    hooks.retry.mockReturnValue(new Promise((resolve) => (answer = resolve)))
    await render(stopped)
    button('Copy the rest')?.click()
    await settle()
    // What the person pressing Close does: another stop dialog may be up by the time the start answers.
    if (mounted) await unmount(mounted)
    mounted = null
    answer({ kind: 'started', operationId: 'op-2' })
    await settle()
    expect(onClose).not.toHaveBeenCalled()
    expect(hooks.show).not.toHaveBeenCalled()
  })

  it.each(['destination_not_found', 'destination_not_a_folder'] as const)(
    'says what is true when the folder went midway (%s), and offers the rest',
    async (type) => {
      await render(stopped, 'move', { type, path: '/disk/backup' })
      expect(target.textContent).toContain('Pick another destination, or')
      expect(target.textContent).toContain('Put the folder back where it was, then retry.')
      expect(target.textContent).not.toContain('originals are untouched')
      expect(target.textContent).not.toContain('nowhere to put')
      expect(button('Move the rest')).toBeDefined()
    },
  )

  it('still says the originals are untouched when the folder was gone before anything went', async () => {
    const none = tally({ total: 4, done: 0, notTransferred: 0, notReached: 4 })
    await render(none, 'move', { type: 'destination_not_found', path: '/disk/backup' })
    expect(target.textContent).toContain('The originals are untouched.')
    expect(button('Retry')).toBeUndefined()
  })
})

describe('files a stopped move left in both places', () => {
  const both = tally({ total: 12, done: 8, inBothPlaces: 3, notTransferred: 0, notReached: 1 })
  const text = () => target.querySelector('.tally')?.textContent ?? ''

  it('says before the press that "Move the rest" compares them and removes the originals', async () => {
    await render(both, 'move')
    expect(button('Move the rest')).toBeDefined()
    expect(text()).toContain('“Move the rest” compares each original with its copy')
  })

  it('promises nothing where there is no such button', async () => {
    hooks.rows = [{ snapshot: keptRow({ status: 'failed', canRetry: false }), progress: null }]
    await render(both, 'move')
    expect(button('Move the rest')).toBeUndefined()
    expect(text()).toContain('Treat the originals in “photos” as the good ones.')
  })

  it('promises nothing after a pulled drive, where both stay', async () => {
    const pulled: WriteOperationError = { type: 'device_disconnected', path: '/disk', side: null }
    await render(both, 'move', pulled)
    expect(text()).toContain('Treat the originals in “photos” as the good ones.')
  })
})

describe('a move that a missing right stopped', () => {
  const denied: WriteOperationError = {
    type: 'source_not_removed',
    path: '/card/photos/closed/a.raw',
    landedAt: '/disk/backup/closed/a.raw',
    cause: {
      type: 'permission_denied',
      path: '/card/photos/closed/a.raw',
      message: 'no',
      errno: 13,
      refusal: 'unclassified',
      refusedFolder: null,
      side: 'source',
    },
  }
  const half = tally({ total: 60, done: 30, inBothPlaces: 30, notTransferred: 0 })

  it('offers the rest, which compares what is in both places', async () => {
    await render(half, 'move', denied)
    expect(target.textContent).toContain('Once you have access, “Move the rest” goes on from here.')
    expect(target.textContent).toContain('“Move the rest” compares each original with its copy')
    expect(target.textContent).not.toContain('delete the original yourself')
    button('Move the rest')?.click()
    await settle()
    expect(hooks.retry).toHaveBeenCalledWith('op-1')
    expect(onRetry).not.toHaveBeenCalled()
  })

  it.each([
    ['the queue has no row of it yet', []],
    ['the row can’t start again: an agent’s, or a drive that came back as another', [false]],
  ])('offers nothing while %s', async (_, rows) => {
    hooks.rows = rows.map((canRetry) => ({ snapshot: keptRow({ status: 'failed', canRetry }), progress: null }))
    await render(half, 'move', denied)
    expect(button('Move the rest')).toBeUndefined()
    expect(button('Retry')).toBeUndefined()
  })

  it('offers it for a rest that stopped before it did anything', async () => {
    await render(tally({ total: 60, done: 0, notTransferred: 0, notReached: 60, goesOn: true }), 'move', denied)
    expect(button('Move the rest')).toBeDefined()
    expect(lines()).toEqual(['60'])
  })

  it('offers nothing for an extract, whose second start does the whole again', async () => {
    await render(tally({ total: 60, done: 30, notTransferred: 0, notReached: 30 }), 'copy', denied, true)
    expect(button('Copy the rest')).toBeUndefined()
    expect(button('Retry')).toBeUndefined()
  })

  it('offers nothing with nothing left to do', async () => {
    await render(tally({ total: 60, done: 60, notTransferred: 0 }), 'move', denied)
    expect(button('Move the rest')).toBeUndefined()
  })
})
