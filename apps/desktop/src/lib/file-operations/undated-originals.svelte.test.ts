/**
 * The main window's host for "Delete the originals?" (#2552). `#lib/tauri-commands` is mocked and the
 * registered `onWriteComplete` callback captured, so each case delivers a move's ending and asserts
 * what the person is asked, and what the host sends back. ❗ Deleting is for good, so most of these are
 * about what must not send a delete.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushSync } from 'svelte'
import type { AppearedDuringMove } from '#lib/ipc/bindings.js'
import type { UndatedOriginalsOutcome, WriteCompleteEvent } from '#lib/tauri-commands/index.js'

let completed: ((e: WriteCompleteEvent) => void) | null = null
const answers = vi.hoisted(() => ({
  // eslint-disable-next-line cmdr/no-confusable-callback-params -- mirrors the real `answerUndatedOriginals`
  send: vi.fn<(operationId: string, answer: string) => Promise<UndatedOriginalsOutcome>>(),
}))

vi.mock('#lib/tauri-commands/index.js', () => ({
  onWriteComplete: vi.fn((cb: (e: WriteCompleteEvent) => void) => {
    completed = cb
    return Promise.resolve(() => {})
  }),
  answerUndatedOriginals: answers.send,
}))

const settings = vi.hoisted(() => ({ policy: 'ask', set: vi.fn() }))
vi.mock('#lib/settings/index.js', () => ({
  getSetting: () => settings.policy,
  setSetting: settings.set,
}))

// A finished move is no live row, and that takes no question down.
vi.mock('./queue/main-window-operations.svelte', () => ({ getMainWindowOperationRows: () => [] }))

let foreground: string | null = null
vi.mock('./foreground-operation.svelte', () => ({ getForegroundOperationId: () => foreground }))

const sessions = vi.hoisted(() => ({ outcome: null as unknown, acquired: vi.fn(), released: vi.fn() }))
vi.mock('./operation-session/window-operation-sessions.svelte', () => ({
  getOperationSessions: () => ({
    acquire: (id: string) => {
      sessions.acquired(id)
      return { outcome: sessions.outcome }
    },
    release: sessions.released,
  }),
}))

vi.mock('#lib/ui/toast/index.js', () => ({ addToast: vi.fn(() => 'toast-id') }))
vi.mock('#lib/logging/logger.js', () => ({
  getAppLogger: () => ({ debug: vi.fn(), info: vi.fn(), warn: vi.fn(), error: vi.fn() }),
}))

import { addToast } from '#lib/ui/toast/index.js'
import { _resetOpenDialogsForTesting, markDialogClosed, markDialogOpen } from '#lib/ui/open-dialogs.svelte.js'
import {
  deleteUndatedOriginals,
  dismissUndatedOriginals,
  getUndatedOriginalsPrompt,
  keepUndatedOriginals,
  startUndatedOriginalsHost,
  stopUndatedOriginalsHost,
} from './undated-originals.svelte'
import { leftBesidesUndated } from './undated-originals-said'

function left(over: Partial<AppearedDuringMove> = {}): AppearedDuringMove {
  return {
    itemCount: 0,
    changedCount: 0,
    unprovenCount: 3,
    undatedCount: 3,
    notHeldCount: 0,
    streamsKeptCount: 0,
    archiveUnconfirmed: false,
    folderName: 'DCIM',
    folderCount: 1,
    ...over,
  }
}

async function settle(): Promise<void> {
  for (let i = 0; i < 25; i++) await Promise.resolve()
  flushSync()
}

async function finish(operationId: string, appearedDuringMove: AppearedDuringMove | null = left()): Promise<void> {
  if (!completed) throw new Error('the host never subscribed to write-complete')
  completed({ operationId, appearedDuringMove } as WriteCompleteEvent)
  await settle()
}

const toasts = () => vi.mocked(addToast).mock.calls.map(([message]) => message)

beforeEach(async () => {
  vi.clearAllMocks()
  _resetOpenDialogsForTesting()
  foreground = null
  settings.policy = 'ask'
  sessions.outcome = null
  answers.send.mockImplementation((_, answer) =>
    Promise.resolve(answer === 'keep' ? { kind: 'kept' } : { kind: 'deleting', operationId: 'op-delete' }),
  )
  await startUndatedOriginalsHost()
})

afterEach(() => {
  stopUndatedOriginalsHost()
  completed = null
})

describe('a move that left undated originals', () => {
  it('asks, and sends the move’s id with the answer and nothing else', async () => {
    await finish('op-1', left({ folderCount: 2 }))
    expect(getUndatedOriginalsPrompt()?.event).toEqual({
      operationId: 'op-1',
      count: 3,
      folderName: 'DCIM',
      severalFolders: true,
    })
    expect(answers.send).not.toHaveBeenCalled()

    await deleteUndatedOriginals(false)
    expect(answers.send.mock.calls).toEqual([['op-1', 'delete']])
    expect(settings.set).not.toHaveBeenCalled()
    expect(getUndatedOriginalsPrompt()).toBeNull()
  })

  it('asks once per move, one after the other, though they ran in the queue', async () => {
    await finish('op-1')
    await finish('op-1')
    await finish('op-2')
    expect(getUndatedOriginalsPrompt()?.operationId).toBe('op-1')
    await keepUndatedOriginals(false)
    await settle()
    expect(getUndatedOriginalsPrompt()?.operationId).toBe('op-2')
    await keepUndatedOriginals(false)
    await settle()
    expect(getUndatedOriginalsPrompt()).toBeNull()
    expect(answers.send.mock.calls).toEqual([
      ['op-1', 'keep'],
      ['op-2', 'keep'],
    ])
  })

  it('says nothing for a move that left none of them', async () => {
    await finish('op-1', null)
    await finish('op-2', left({ undatedCount: 0 }))
    expect(getUndatedOriginalsPrompt()).toBeNull()
    expect(answers.send).not.toHaveBeenCalled()
  })

  it('waits behind any dialog, and says so unless that’s the move’s own', async () => {
    foreground = 'op-1'
    markDialogOpen('transfer-progress')
    await finish('op-1')
    expect(getUndatedOriginalsPrompt()).toBeNull()
    expect(addToast).not.toHaveBeenCalled()

    foreground = null
    markDialogClosed('transfer-progress')
    await settle()
    await vi.waitFor(() => {
      expect(getUndatedOriginalsPrompt()?.operationId).toBe('op-1')
    })

    await keepUndatedOriginals(false)
    markDialogOpen('transfer-confirmation')
    await finish('op-2')
    expect(getUndatedOriginalsPrompt()).toBeNull()
    expect(toasts()).toEqual([
      'A move has a question for you about its originals. You’ll see it as soon as the open dialog closes.',
    ])
  })
})

describe('“Always do this”', () => {
  it('stores the button that was pressed', async () => {
    await finish('op-1')
    await keepUndatedOriginals(true)
    await finish('op-2')
    await deleteUndatedOriginals(true)
    expect(settings.set.mock.calls).toEqual([
      ['fileOperations.undatedOriginals', 'keep'],
      ['fileOperations.undatedOriginals', 'delete'],
    ])
  })

  it('stores nothing when the question is closed, which keeps them', async () => {
    await finish('op-1')
    await dismissUndatedOriginals()
    expect(answers.send.mock.calls).toEqual([['op-1', 'keep']])
    expect(settings.set).not.toHaveBeenCalled()
  })
})

describe('the setting', () => {
  it('keeps them without asking', async () => {
    settings.policy = 'keep'
    await finish('op-1')
    expect(getUndatedOriginalsPrompt()).toBeNull()
    expect(answers.send.mock.calls).toEqual([['op-1', 'keep']])
  })

  it('has them deleted without asking, and says it’s the setting’s word', async () => {
    settings.policy = 'delete'
    await finish('op-1')
    expect(getUndatedOriginalsPrompt()).toBeNull()
    expect(answers.send.mock.calls).toEqual([['op-1', 'delete_as_always']])
  })

  it('asks all the same when the backend says that a person has to', async () => {
    settings.policy = 'delete'
    answers.send.mockResolvedValueOnce({ kind: 'askThePerson' })
    await finish('op-agent')
    expect(getUndatedOriginalsPrompt()?.operationId).toBe('op-agent')
    expect(sessions.acquired).not.toHaveBeenCalled()
  })
})

describe('what the delete did', () => {
  const ended = (filesProcessed: number, filesSkipped: number) => ({
    kind: 'complete',
    event: { filesProcessed, filesSkipped },
  })

  it('says how many went and how many stayed', async () => {
    sessions.outcome = ended(5, 2)
    await finish('op-1')
    await deleteUndatedOriginals(false)
    await settle()
    expect(sessions.acquired).toHaveBeenCalledWith('op-delete')
    expect(sessions.released).toHaveBeenCalledWith('op-delete')
    expect(toasts()).toEqual([
      'Deleted 3 originals. 2 originals stay where they are: Cmdr couldn’t confirm that they match their copies.',
    ])
  })

  it('says that all of them stay when the backend no longer knows them', async () => {
    answers.send.mockResolvedValueOnce({ kind: 'nothingWaits' })
    await finish('op-1')
    await deleteUndatedOriginals(false)
    expect(toasts()).toEqual(['The originals stay where they are: Cmdr can’t check them against their copies anymore.'])
    expect(getUndatedOriginalsPrompt()).toBeNull()
  })
})

describe('the move’s own message', () => {
  it('leaves out what the question or the delete says, and has it all with the setting on Keep', () => {
    expect(leftBesidesUndated(left())).toBeNull()
    expect(leftBesidesUndated(left({ unprovenCount: 4 }))?.unprovenCount).toBe(1)
    expect(leftBesidesUndated(left({ changedCount: 1 }))).toMatchObject({ changedCount: 1, unprovenCount: 0 })
    settings.policy = 'keep'
    expect(leftBesidesUndated(left())?.unprovenCount).toBe(3)
  })
})
