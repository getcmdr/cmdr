/**
 * The clash prompt's two helpers, through a real host and real sessions: the
 * line saying whether the two files hold the same bytes, and "Show differences…".
 * The host is the main window's (`OperationConflictDialog`), whose one dialog
 * stays up from one operation's clash to the next one's; the progress dialog's
 * side is pinned in `TransferProgressDialog.conflict.test.ts`.
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { flushSync, mount, unmount } from 'svelte'
import type {
  ConflictCompareVerdict,
  WriteConflictComparedEvent,
  WriteConflictCompareProgressEvent,
  WriteConflictEvent,
} from '#lib/ipc/bindings.js'
import type { openCompareWindow } from '#lib/file-compare/open-compare.js'

type ClashEvent = WriteConflictEvent | WriteConflictCompareProgressEvent | WriteConflictComparedEvent

const backend = vi.hoisted(() => {
  const streams = {
    conflict: new Set<(event: never) => void>(),
    compareProgress: new Set<(event: never) => void>(),
    compared: new Set<(event: never) => void>(),
  }
  const subscribe = (stream: Set<(event: never) => void>) => (listener: (event: never) => void) => {
    stream.add(listener)
    return Promise.resolve(() => stream.delete(listener))
  }
  const quiet = () => Promise.resolve(() => {})
  return {
    streams,
    openCompareWindow: vi.fn<typeof openCompareWindow>(),
    commands: {
      notifyDialogOpened: () => Promise.resolve(),
      notifyDialogClosed: () => Promise.resolve(),
      listOperations: () => Promise.resolve([]),
      pauseOperation: () => Promise.resolve(),
      resumeOperation: () => Promise.resolve(),
      resolveWriteConflict: vi.fn(() => Promise.resolve('resolved')),
      retryConflictCompare: vi.fn(() => Promise.resolve(true)),
      onWriteConflict: subscribe(streams.conflict),
      onWriteConflictCompareProgress: subscribe(streams.compareProgress),
      onWriteConflictCompared: subscribe(streams.compared),
      onWriteConflictResolved: quiet,
      onWriteProgress: quiet,
      onWriteComplete: quiet,
      onWriteError: quiet,
      onWriteCancelled: quiet,
      onWriteSettled: quiet,
      onOperationsChanged: quiet,
    },
  }
})
vi.mock('#lib/tauri-commands/index.js', () => backend.commands)
vi.mock('#lib/file-compare/open-compare.js', () => ({ openCompareWindow: backend.openCompareWindow }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ setFocus: () => Promise.resolve() }) }))
vi.mock('#lib/settings/reactive-settings.svelte.js', () => ({
  formatFileSize: vi.fn((n: number) => `${String(n)} B`),
  getFileSizeFormat: vi.fn(() => 'binary'),
  getFileSizeUnit: vi.fn(() => 'bytes'),
}))

import OperationConflictDialog from '../OperationConflictDialog.svelte'
import { startOperationConflictHost, stopOperationConflictHost } from '../operation-conflict.svelte'
import { destroyOperationSessions, initOperationSessions } from '../operation-session/window-operation-sessions.svelte'
import { CONFLICT_KEYS, DECISION_KEYS_ARM_MS } from '../decision-keys'
import { ARM_QUIET_MS } from '#lib/ui/started-elsewhere-guard.js'
import { buttonLabel } from '../test-button-label'

/** Two local files of one size: the clash the engine compares by itself. */
function clash(over: Partial<WriteConflictEvent> = {}): WriteConflictEvent {
  return {
    operationId: 'op-a',
    conflictId: 1,
    sourcePath: '/Users/test/src/report.pdf',
    destinationPath: '/Users/test/dest/report.pdf',
    sourceSize: { kind: 'exact', bytes: 4096 },
    destinationSize: { kind: 'exact', bytes: 4096 },
    sourceModified: 1_700_000_000,
    destinationModified: 1_700_000_000,
    destinationIsNewer: false,
    sizeDifference: 0,
    compareVolumes: { source: 'src-vol', destination: 'dest-vol' },
    comparing: true,
    ...over,
  }
}

async function emit(stream: Set<(event: never) => void>, event: ClashEvent): Promise<void> {
  for (const listener of stream) listener(event as never)
  await settle()
}
const raise = (event: WriteConflictEvent) => emit(backend.streams.conflict, event)
const progress = (event: Partial<WriteConflictCompareProgressEvent> = {}) =>
  emit(backend.streams.compareProgress, {
    operationId: 'op-a',
    conflictId: 1,
    bytesCompared: 1024,
    totalBytes: 4096,
    ...event,
  })
const compared = (verdict: ConflictCompareVerdict, of: Partial<WriteConflictComparedEvent> = {}) =>
  emit(backend.streams.compared, { operationId: 'op-a', conflictId: 1, verdict, ...of })

/** Lets pending promises, effects, and a live region's next frame land. */
async function settle(): Promise<void> {
  flushSync()
  await vi.advanceTimersByTimeAsync(50)
  flushSync()
}

/** Leaves the prompt on screen long enough for its keys to go live. */
async function arm(): Promise<void> {
  await vi.advanceTimersByTimeAsync(ARM_QUIET_MS + DECISION_KEYS_ARM_MS)
  flushSync()
}

/** A real keypress: it lands wherever the focus is, as the webview sends it. */
async function press(letter: string): Promise<void> {
  const init = { key: letter.toLowerCase(), code: `Key${letter}`, bubbles: true, cancelable: true }
  document.activeElement?.dispatchEvent(new KeyboardEvent('keydown', init))
  document.activeElement?.dispatchEvent(new KeyboardEvent('keyup', init))
  await settle()
}

const line = () => document.querySelector<HTMLElement>('[data-compare]')
const button = (label: string) =>
  Array.from(document.querySelectorAll('button')).find((b) => buttonLabel(b) === label) ?? null
const spoken = () => document.querySelector('.conflict-section [data-live-announcer]')?.textContent

let mounted: ReturnType<typeof mount> | null = null

beforeEach(async () => {
  vi.useFakeTimers()
  document.body.innerHTML = ''
  vi.clearAllMocks()
  backend.openCompareWindow.mockResolvedValue(undefined)
  await initOperationSessions()
  await startOperationConflictHost()
  mounted = mount(OperationConflictDialog, { target: document.body })
})

afterEach(() => {
  if (mounted) void unmount(mounted)
  mounted = null
  stopOperationConflictHost()
  destroyOperationSessions()
  vi.useRealTimers()
})

describe('whether the two files hold the same bytes', () => {
  it('says nothing for a clash the engine doesn’t compare', async () => {
    await raise(clash({ comparing: false }))
    expect(line()).toBeNull()
  })

  it('holds its line from the start, so the verdict moves nothing', async () => {
    await raise(clash())
    expect(line()?.dataset.compare).toBe('comparing')
    expect(line()?.querySelector('[role="progressbar"]')?.getAttribute('aria-valuenow')).toBe('0')
    await progress()
    expect(line()?.querySelector('[role="progressbar"]')?.getAttribute('aria-valuenow')).toBe('25')
  })

  it('sits with the facts, not with the buttons', async () => {
    await raise(clash())
    expect(line()?.closest('.conflict-comparison')).not.toBeNull()
    expect(line()?.closest('.conflict-choices')).toBeNull()
  })

  it.each<[ConflictCompareVerdict, string]>([
    [{ type: 'same' }, 'Same contents'],
    [{ type: 'sameExceptTags' }, 'Same contents, different tags'],
    [{ type: 'sameExceptMetadata' }, 'Same contents, different metadata'],
    [{ type: 'differs' }, 'Different contents'],
    [{ type: 'unreadable', side: 'source' }, 'Couldn’t read the incoming file.'],
    [{ type: 'unreadable', side: 'destination' }, 'Couldn’t read the existing file.'],
  ])('%o reads “%s”, with an icon, and is spoken', async (verdict, text) => {
    await raise(clash())
    await compared(verdict)
    expect(line()?.dataset.compare).toBe(verdict.type)
    expect(line()?.textContent).toContain(text)
    expect(line()?.querySelector('svg')).not.toBeNull()
    expect(spoken()).toBe(text)
  })

  it('shows the operation’s next clash without the last one’s verdict', async () => {
    await raise(clash())
    await compared({ type: 'same' })
    await raise(clash({ conflictId: 2 }))
    expect(line()?.dataset.compare).toBe('comparing')
  })
})

describe('one operation’s clash 1 after another’s', () => {
  /** Both operations wait on their first clash; A's is answered from the keyboard. */
  async function answerAWithBWaiting(): Promise<void> {
    await raise(clash())
    await raise(clash({ operationId: 'op-b', destinationPath: '/Users/test/dest/other.pdf' }))
    await compared({ type: 'same' })
    expect(line()?.dataset.compare).toBe('same')
    await arm()
    // No settle in between: the very first render of B's clash is what's under test.
    document.activeElement?.dispatchEvent(new KeyboardEvent('keydown', { key: 's', code: 'KeyS', bubbles: true }))
    for (let i = 0; i < 10; i++) await Promise.resolve()
    flushSync()
    expect(document.querySelector('.conflict-filename')?.textContent.trim()).toBe('other.pdf')
  }

  it('doesn’t take over its verdict', async () => {
    await answerAWithBWaiting()
    expect(line()?.dataset.compare).toBe('comparing')
    await settle()
    expect(line()?.dataset.compare).toBe('comparing')
    await compared({ type: 'differs' }, { operationId: 'op-b' })
    expect(line()?.dataset.compare).toBe('differs')
  })

  it('shows a verdict that came while it waited its turn', async () => {
    await raise(clash())
    await raise(clash({ operationId: 'op-b' }))
    await compared({ type: 'differs' }, { operationId: 'op-b' })
    expect(line()?.dataset.compare).toBe('comparing')
    await arm()
    await press(CONFLICT_KEYS.skip)
    expect(line()?.dataset.compare).toBe('differs')
  })

  it('arms its keys afresh, so a double-tap doesn’t answer both', async () => {
    await answerAWithBWaiting()
    await press(CONFLICT_KEYS.overwriteAll)
    expect(backend.commands.resolveWriteConflict).toHaveBeenCalledTimes(1)
    await arm()
    await press(CONFLICT_KEYS.overwriteAll)
    expect(backend.commands.resolveWriteConflict).toHaveBeenLastCalledWith('op-b', 1, 'overwrite', true)
  })
})

describe('“Try again”', () => {
  it('compares again, and leaves the letter keys working with the focus it had', async () => {
    await raise(clash())
    await compared({ type: 'unreadable', side: 'source' })
    await arm()
    const retry = button('Try again')
    // The press itself, which lets focus into a dialog that opened on its own.
    retry?.dispatchEvent(new MouseEvent('pointerdown', { bubbles: true }))
    retry?.focus()
    expect(document.activeElement).toBe(retry)
    retry?.click()
    await settle()

    expect(backend.commands.retryConflictCompare).toHaveBeenCalledExactlyOnceWith('op-a', 1)
    expect(line()?.dataset.compare).toBe('comparing')
    expect(button('Try again')).toBeNull()
    expect(document.activeElement?.closest('.conflict-section')).not.toBeNull()

    await press(CONFLICT_KEYS.overwrite)
    expect(backend.commands.resolveWriteConflict).toHaveBeenCalledExactlyOnceWith('op-a', 1, 'overwrite', false)
  })

  it('says so again when the file still can’t be read', async () => {
    await raise(clash())
    await compared({ type: 'unreadable', side: 'source' })
    button('Try again')?.click()
    await compared({ type: 'unreadable', side: 'source' })
    expect(button('Try again')).not.toBeNull()
    expect(spoken()).toBe('Couldn’t read the incoming file.')
  })
})

describe('“Show differences…”', () => {
  it('opens the existing file on the left and the incoming one on the right, and answers nothing', async () => {
    await raise(clash({ comparing: false }))
    button('Show differences…')?.click()
    await settle()
    expect(backend.openCompareWindow).toHaveBeenCalledExactlyOnceWith(
      { path: '/Users/test/dest/report.pdf', volumeId: 'dest-vol' },
      { path: '/Users/test/src/report.pdf', volumeId: 'src-vol' },
    )
    expect(backend.commands.resolveWriteConflict).not.toHaveBeenCalled()
    expect(document.querySelector('.conflict-section')).not.toBeNull()
  })

  it('answers to V, a letter nothing else on the prompt uses', async () => {
    const letters = Object.values(CONFLICT_KEYS)
    expect(new Set(letters).size).toBe(letters.length)
    await raise(clash())
    expect(button('Show differences…')?.getAttribute('aria-keyshortcuts')).toBe('V')
    await arm()
    await press('V')
    expect(backend.openCompareWindow).toHaveBeenCalledTimes(1)
  })

  it('is a cell of the answers’ grid, in a section of its own', async () => {
    await raise(clash())
    const grid = document.querySelector('.conflict-choices')
    expect(button('Show differences…')?.parentElement).toBe(grid)
    expect(grid?.querySelectorAll('hr')).toHaveLength(2)
  })

  it('leaves no empty section behind when the two can’t be opened', async () => {
    await raise(clash({ compareVolumes: null }))
    expect(button('Show differences…')).toBeNull()
    expect(document.querySelectorAll('.conflict-choices hr')).toHaveLength(1)
    await arm()
    await press('V')
    expect(backend.openCompareWindow).not.toHaveBeenCalled()
  })
})
