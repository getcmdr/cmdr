/**
 * What the progress dialog turns into when a copy or move left files behind (#261): the summary, its keys
 * and buttons, a Retry's own summary, and the one the queue opens later.
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { mount, tick, unmount } from 'svelte'
import type {
  OperationSnapshot,
  WriteCompleteEvent,
  WriteSettledEvent,
  WriteProgressEvent,
} from '#lib/tauri-commands/index.js'
import {
  destroyOperationSessions,
  initOperationSessions,
} from '#lib/file-operations/operation-session/window-operation-sessions.svelte.js'
import TransferProgressDialog from './TransferProgressDialog.svelte'
import type { RetryOf } from '#lib/ipc/bindings.js'
import { DECISION_KEYS_ARM_MS } from '../decision-keys'
import { takeStartedRetry } from '../partly-done/started-retries'
import type { FolderNames } from '../queue/row-items'
import { keptEndingOf, type KeptEnding } from '../partly-done/kept-operation'
import { completed, FOUR, keptRow, leftItem, leftList, tally } from '../partly-done/test-left-behind'

const hooks = vi.hoisted(() => ({
  complete: null as ((e: WriteCompleteEvent) => void) | null,
  settled: null as ((e: WriteSettledEvent) => void) | null,
  progress: null as ((e: WriteProgressEvent) => void) | null,
  keepOpen: true,
  retry: vi.fn<(id: string) => Promise<unknown>>(),
  show: vi.fn(() => Promise.resolve()),
  openLog: vi.fn(() => Promise.resolve()),
  rows: [] as { snapshot: OperationSnapshot; progress: null }[],
}))

vi.mock('#lib/operation-log/operation-log-trigger.svelte.js', () => ({ openOperationLog: hooks.openLog }))
vi.mock('#lib/operation-log/recording.js', () => ({ isOperationLogRecording: () => true }))
vi.mock('#lib/file-operations/queue/main-window-operations.svelte.js', () => ({
  getMainWindowOperationRows: () => hooks.rows,
}))

vi.mock('#lib/tauri-commands/index.js', () => ({
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
  copyBetweenVolumes: vi.fn(() => Promise.resolve({ operationId: 'op-1' })),
  moveBetweenVolumes: vi.fn(() => Promise.resolve({ operationId: 'op-1' })),
  copyFiles: vi.fn(() => Promise.resolve({ operationId: 'op-1' })),
  deleteFiles: vi.fn(() => Promise.resolve({ operationId: 'op-1' })),
  trashFiles: vi.fn(() => Promise.resolve({ operationId: 'op-1' })),
  changeAttributes: vi.fn(() => Promise.resolve({ operationId: 'op-1' })),
  onWriteProgress: vi.fn((cb: (e: WriteProgressEvent) => void) => {
    hooks.progress = cb
    return Promise.resolve(() => {})
  }),
  onWriteComplete: vi.fn((cb: (e: WriteCompleteEvent) => void) => {
    hooks.complete = cb
    return Promise.resolve(() => {})
  }),
  onWriteError: vi.fn(() => Promise.resolve(() => {})),
  onWriteCancelled: vi.fn(() => Promise.resolve(() => {})),
  onWriteSettled: vi.fn((cb: (e: WriteSettledEvent) => void) => {
    hooks.settled = cb
    return Promise.resolve(() => {})
  }),
  onWriteConflict: vi.fn(() => Promise.resolve(() => {})),
  onWriteConflictResolved: vi.fn(() => Promise.resolve(() => {})),
  resolveWriteConflict: vi.fn(() => Promise.resolve('resolved')),
  cancelOperation: vi.fn(() => Promise.resolve()),
  cancelWriteOperation: vi.fn(() => Promise.resolve()),
  cancelScanPreview: vi.fn(() => Promise.resolve()),
  checkScanPreviewStatus: vi.fn(() => Promise.resolve(null)),
  onScanPreviewProgress: vi.fn(() => Promise.resolve(() => {})),
  onScanPreviewComplete: vi.fn(() => Promise.resolve(() => {})),
  onScanPreviewError: vi.fn(() => Promise.resolve(() => {})),
  onScanPreviewCancelled: vi.fn(() => Promise.resolve(() => {})),
  pauseOperation: vi.fn(() => Promise.resolve()),
  resumeOperation: vi.fn(() => Promise.resolve()),
  onOperationsChanged: vi.fn(() => Promise.resolve(() => {})),
  getOperationLogDetail: vi.fn(() => Promise.resolve(null)),
  rollbackOperation: vi.fn(() => Promise.resolve({ inverseOpId: 'op-2' })),
  retryFailedOperation: hooks.retry,
  requestForegroundOperation: hooks.show,
  releaseTransferTree: vi.fn(() => Promise.resolve()),
  listOperations: vi.fn(() =>
    Promise.resolve<OperationSnapshot[]>([
      {
        operationId: 'op-1',
        operationType: 'copy',
        status: 'running',
        source: '/Users/test',
        destination: '/Users/dest',
        rollbackSupport: 'supported',
        reverses: null,
        error: null,
        notTransferred: null,
        canRetry: false,
        conflictPolicy: 'skip',
        startedAt: null,
        items: null,
      },
    ]),
  ),
  DEFAULT_VOLUME_ID: 'root',
}))

vi.mock('#lib/settings/index.js', () => ({
  getSetting: vi.fn((key: string) => (key === 'fileOperations.keepProgressOpenWhenDone' ? hooks.keepOpen : 500)),
}))

vi.mock('#lib/settings/reactive-settings.svelte.js', () => ({
  formatFileSize: vi.fn((n: number) => `${String(n)} B`),
  getFileSizeFormat: vi.fn(() => 'binary'),
  getFileSizeUnit: vi.fn(() => 'bytes'),
}))

vi.mock('#lib/stores/volume-store.svelte.js', () => ({
  getVolumes: () => [{ id: 'root', name: 'Macintosh HD', path: '/', category: 'main_volume', isEjectable: false }],
}))

async function flushPromises(): Promise<void> {
  for (let i = 0; i < 10; i++) {
    await vi.advanceTimersByTimeAsync(0)
    await tick()
  }
}

beforeEach(async () => {
  vi.useFakeTimers()
  hooks.complete = null
  hooks.settled = null
  hooks.progress = null
  hooks.keepOpen = false
  hooks.retry.mockReset().mockResolvedValue({ kind: 'started', operationId: 'op-2' })
  hooks.show.mockClear()
  hooks.openLog.mockClear()
  hooks.rows = [{ snapshot: keptRow(), progress: null }]
  await initOperationSessions()
})

afterEach(() => {
  destroyOperationSessions()
  vi.useRealTimers()
})

const threeQuarters: WriteProgressEvent = {
  operationId: 'op-1',
  operationType: 'copy',
  phase: 'copying',
  currentFile: 'a.txt',
  filesDone: 525,
  filesTotal: 700,
  bytesDone: 750,
  bytesTotal: 1_000,
}

/** The dialog on a copy that just ended with files left behind, or opened on one the queue kept. */
async function showSummary(
  event = completed(),
  {
    retryOf = null,
    kept = null,
    destinationPath = '/disk/backup',
    names,
    progressFirst = false,
  }: {
    retryOf?: RetryOf | null
    kept?: KeptEnding | null
    destinationPath?: string
    names?: FolderNames
    /** Three quarters are done, and said, before it ends. */
    progressFirst?: boolean
  } = {},
) {
  let closed = false
  const calls = {
    onComplete: vi.fn(),
    onDoneClosed: vi.fn(() => {
      closed = true
    }),
    onError: vi.fn(),
    onCancelled: vi.fn(),
  }
  const target = document.createElement('div')
  document.body.appendChild(target)
  const adopts = retryOf !== null || kept !== null
  const component = mount(TransferProgressDialog, {
    target,
    props: {
      // The app's parent drops the dialog's props the moment it closes, so a read after that throws.
      get operationType(): 'copy' {
        if (closed) throw new TypeError('read a prop of a closed dialog')
        return 'copy'
      },
      sourcePaths: ['/card/photos'],
      sourceFolderPath: '/card/photos',
      destinationPath,
      sourceVolumeId: 'root',
      destVolumeId: 'root',
      initiator: 'user',
      ...(adopts ? { adoptOperationId: 'op-1', retryOf, kept, names } : {}),
      ...calls,
    },
  })
  await flushPromises()
  if (progressFirst) {
    hooks.progress?.(threeQuarters)
    await flushPromises()
    await vi.advanceTimersByTimeAsync(1_000)
    expect(target.textContent).toContain('75% done')
  }
  if (kept === null) hooks.complete?.(event)
  await flushPromises()
  const dialog = target.querySelector<HTMLElement>('[role="dialog"]')
  if (!dialog) throw new Error('no dialog')
  const button = (name: string) =>
    [...dialog.querySelectorAll('button')].find((candidate) => candidate.textContent.trim().startsWith(name))
  /** R and Return answer only once the summary has been up for a moment. */
  const armKeys = async () => {
    await vi.advanceTimersByTimeAsync(DECISION_KEYS_ARM_MS)
  }
  const press = async (key: string) => {
    dialog.dispatchEvent(
      new KeyboardEvent('keydown', { key, code: `Key${key.toUpperCase()}`, bubbles: true, cancelable: true }),
    )
    await flushPromises()
  }
  return { ...calls, dialog, button, press, armKeys, close: () => unmount(component) }
}

const title = (dialog: HTMLElement) => dialog.querySelector('#progress-dialog-title')?.textContent.trim()

describe('a copy that left files behind', () => {
  it('turns into the summary whatever the setting says: the count, the files, and no bars', async () => {
    const { dialog, onComplete, onDoneClosed, close } = await showSummary()

    expect(title(dialog)).toBe('Copied 696 of 700 files')
    expect(dialog.querySelector('.left-behind-icon')).not.toBeNull()
    expect(dialog.textContent).toContain('4 files couldn’t be copied. Everything else is in “backup”.')
    expect(dialog.querySelector('[role="tree"]')?.textContent).toContain('No permission')
    expect(dialog.querySelector('[role="progressbar"]')).toBeNull()
    expect(dialog.textContent).not.toContain('already existed')
    expect(onComplete).toHaveBeenCalledWith(expect.objectContaining({ leftBehind: 4, filesSkipped: 0 }), {
      keptOpen: true,
    })
    expect(onDoneClosed).not.toHaveBeenCalled()
    await close()
  })

  it('puts the focus on Close, and Return closes without retrying', async () => {
    const { button, press, armKeys, onDoneClosed, close } = await showSummary()
    expect(document.activeElement).toBe(button('Close'))

    await armKeys()
    await press('Enter')

    expect(onDoneClosed).toHaveBeenCalledTimes(1)
    expect(hooks.retry).not.toHaveBeenCalled()
    await close()
  })

  it('takes no R in the moment it came up, which can be mid-keystroke', async () => {
    const { press, close } = await showSummary()
    await press('r')
    expect(hooks.retry).not.toHaveBeenCalled()
    await close()
  })

  it('retries with R, says so at once, and takes no second press', async () => {
    let start: (outcome: unknown) => void = () => {}
    hooks.retry.mockImplementation(() => new Promise((resolve) => (start = resolve)))
    const { button, press, armKeys, onDoneClosed, close } = await showSummary()
    await armKeys()

    await press('r')
    expect(button('Starting…')?.getAttribute('aria-disabled')).toBe('true')
    await press('r')
    button('Starting…')?.click()
    expect(hooks.retry).toHaveBeenCalledTimes(1)
    expect(hooks.retry).toHaveBeenCalledWith('op-1')

    start({ kind: 'started', operationId: 'op-2' })
    await flushPromises()
    expect(onDoneClosed).toHaveBeenCalledTimes(1)
    expect(hooks.show).toHaveBeenCalledWith('op-2')
    await close()
  })

  it('stays, and says why, when the retry can’t start', async () => {
    hooks.retry.mockRejectedValue({ type: 'device_disconnected', path: '/disk', side: null })
    const { dialog, button, onDoneClosed, close } = await showSummary()
    button('Retry')?.click()
    await flushPromises()
    expect(dialog.querySelector('[role="alert"]')?.textContent).toBeTruthy()
    expect(button('Retry')?.getAttribute('aria-disabled')).not.toBe('true')
    expect(onDoneClosed).not.toHaveBeenCalled()
    await close()
  })

  it('waits with Retry until the queue has the row', async () => {
    hooks.rows = []
    const { button, press, armKeys, close } = await showSummary()
    expect(button('Retry')?.getAttribute('aria-disabled')).toBe('true')
    await armKeys()
    await press('r')
    expect(hooks.retry).not.toHaveBeenCalled()
    await close()
  })

  it('has no Retry when it can help no file', async () => {
    const refused = leftList([leftItem('/card/a:b', 'nameRefused')], { retryMayHelp: false })
    const { dialog, button, close } = await showSummary(
      completed({ filesProcessed: 1, filesSkipped: 1, notTransferred: refused }),
    )
    expect(title(dialog)).toBe('The file couldn’t be copied')
    expect(button('Retry')).toBeUndefined()
    expect(dialog.textContent).toContain('Retry can’t help here')
    await close()
  })

  it('opens the operation log on this job', async () => {
    const { button, onDoneClosed, close } = await showSummary()
    button('Show all files in the operation log')?.click()
    expect(onDoneClosed).toHaveBeenCalledTimes(1)
    expect(hooks.openLog).toHaveBeenCalledWith({ startOpId: 'op-1' })
    await close()
  })

  it('counts what was skipped apart from what couldn’t go', async () => {
    const { dialog, close } = await showSummary(completed({ filesSkipped: 16 }))
    expect(title(dialog)).toBe('Copied 684 of 700 files')
    expect(dialog.textContent).toContain('Skipped 12 files that already existed')
    await close()
  })
})

describe('after a Retry', () => {
  const first: RetryOf = { total: 700, done: 696 }

  it('speaks of the whole job, with no Undo', async () => {
    const one = leftList([leftItem('/card/photos/march/IMG_4.raw')])
    const { dialog, button, close } = await showSummary(
      completed({ filesProcessed: 4, filesSkipped: 1, notTransferred: one }),
      { retryOf: first },
    )
    expect(title(dialog)).toBe('1 file still couldn’t be copied')
    expect(dialog.textContent).toContain('699 of 700 files are now in “backup”.')
    expect(button('Undo')).toBeUndefined()
    expect(button('Retry')).toBeDefined()
    await close()
  })

  it('says so when everything arrived, and offers only Close', async () => {
    const { dialog, button, close } = await showSummary(
      completed({ filesProcessed: 4, filesSkipped: 0, notTransferred: null }),
      { retryOf: first },
    )
    expect(title(dialog)).toBe('Copied the last 4 files')
    expect(dialog.textContent).toContain('All 700 files are now in “backup”.')
    expect(dialog.querySelector('.left-behind-icon')).toBeNull()
    expect(dialog.querySelector('[role="tree"]')).toBeNull()
    expect(button('Undo')).toBeUndefined()
    expect(button('Close')).toBeDefined()
    await close()
  })
})

describe('a Retry into the top folder of a server or phone', () => {
  it('names the server, in the Retry’s own summary too', async () => {
    const named = { source: 'photos', destination: 'testnas' }
    const { dialog, button, close } = await showSummary(
      completed({ filesProcessed: 4, filesSkipped: 1, notTransferred: leftList([leftItem('/card/photos/a.raw')]) }),
      { retryOf: { total: 700, done: 696 }, destinationPath: '/', names: named },
    )
    expect(dialog.textContent).toContain('699 of 700 files are now in “testnas”.')
    button('Retry')?.click()
    await flushPromises()
    expect(takeStartedRetry('op-2')).toMatchObject({ destinationPath: '/', names: named })
    await close()
  })
})

it('leaves no “75% done” behind for a screen reader once it’s over', async () => {
  const { dialog, close } = await showSummary(completed(), { progressFirst: true })
  expect(title(dialog)).toBe('Copied 696 of 700 files')
  expect(dialog.textContent).not.toContain('% done')
  await close()
})

it('opens on a job the queue kept, and closes only when asked', async () => {
  const kept = keptEndingOf(keptRow({ notTransferred: { ...FOUR, tally: tally() } }))
  const { dialog, onComplete, onCancelled, button, onDoneClosed, close } = await showSummary(completed(), { kept })
  expect(title(dialog)).toBe('Copied 696 of 700 files')
  expect(dialog.querySelectorAll('[role="treeitem"]').length).toBeGreaterThan(1)
  expect(onComplete).not.toHaveBeenCalled()
  expect(onCancelled).not.toHaveBeenCalled()
  button('Close')?.click()
  expect(onDoneClosed).toHaveBeenCalledTimes(1)
  await close()
})

it('says while it runs how many it left behind, and leaves them out of the count', async () => {
  const { dialog, close } = await showSummary(completed(), { kept: null, retryOf: null }).then(async (shown) => {
    await shown.close()
    const target = document.createElement('div')
    document.body.appendChild(target)
    const component = mount(TransferProgressDialog, {
      target,
      props: {
        operationType: 'copy',
        sourceFolderPath: '/card/photos',
        destinationPath: '/disk/backup',
        adoptOperationId: 'op-7',
        onComplete: vi.fn(),
        onCancelled: vi.fn(),
        onError: vi.fn(),
      },
    })
    await flushPromises()
    return { dialog: target, close: () => unmount(component) }
  })
  hooks.progress?.({
    operationId: 'op-7',
    operationType: 'copy',
    phase: 'copying',
    currentFile: 'a',
    filesDone: 412,
    filesTotal: 700,
    bytesDone: 1,
    bytesTotal: 2,
    filesLeftBehind: 4,
  })
  await flushPromises()
  expect(dialog.textContent).toContain('4 files couldn’t be copied. Cmdr is carrying on')
  expect(dialog.textContent).toContain('408 / 700')
  await close()
})
