/**
 * The main window's host for "make this archive anyway?" (#2306). `#lib/tauri-commands` is mocked
 * and the registered `onWriteUnopenableArchive` callback captured, so each case delivers the
 * backend's event and asserts what the person sees and what the host sends back. The queue and the
 * reconcile are `parked-question.svelte.ts`'s, pinned by `locked-sources.svelte.test.ts`.
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { flushSync } from 'svelte'
import type { WriteUnopenableArchiveEvent } from '#lib/tauri-commands/index.js'
import type { OperationRow } from './queue/operations-store.svelte'

let askedCb: ((e: WriteUnopenableArchiveEvent) => void) | null = null

vi.mock('#lib/tauri-commands/index.js', () => ({
  onWriteUnopenableArchive: vi.fn((cb: (e: WriteUnopenableArchiveEvent) => void) => {
    askedCb = cb
    return Promise.resolve(() => {})
  }),
  answerUnopenableArchive: vi.fn(() => Promise.resolve('answered')),
  cancelOperation: vi.fn(() => Promise.resolve()),
}))

const rows: OperationRow[] = []
vi.mock('./queue/main-window-operations.svelte', () => ({
  getMainWindowOperationRows: () => rows,
}))

let foreground: string | null = null
vi.mock('./foreground-operation.svelte', () => ({
  getForegroundOperationId: () => foreground,
}))

vi.mock('#lib/ui/toast/index.js', () => ({
  addToast: vi.fn(() => 'toast-id'),
}))

vi.mock('#lib/logging/logger.js', () => ({
  getAppLogger: () => ({ debug: vi.fn(), info: vi.fn(), warn: vi.fn(), error: vi.fn() }),
}))

import { answerUnopenableArchive, cancelOperation } from '#lib/tauri-commands/index.js'
import { addToast } from '#lib/ui/toast/index.js'
import { _resetOpenDialogsForTesting, markDialogClosed, markDialogOpen } from '#lib/ui/open-dialogs.svelte.js'
import {
  cancelUnopenableArchivePrompt,
  getUnopenableArchivePrompt,
  makeUnopenableArchiveAnyway,
  makeZipInstead,
  startUnopenableArchiveHost,
  stopUnopenableArchiveHost,
} from './unopenable-archive.svelte'

const question: WriteUnopenableArchiveEvent = {
  operationId: 'op-1',
  operationType: 'compress',
  archivePath: '/Backups/photos.7z',
  limit: 'listMemory',
  max: 1_073_741_824,
  canMakeZip: true,
  originalsStay: false,
}

async function deliver(): Promise<void> {
  if (!askedCb) throw new Error('the host never subscribed to write-unopenable-archive')
  askedCb(question)
  for (let i = 0; i < 25; i++) await Promise.resolve()
  flushSync()
}

beforeEach(async () => {
  vi.clearAllMocks()
  _resetOpenDialogsForTesting()
  foreground = null
  await startUnopenableArchiveHost()
})

afterEach(() => {
  stopUnopenableArchiveHost()
  askedCb = null
})

describe('a compress whose archive Cmdr couldn’t open', () => {
  it('makes it anyway when the person says so', async () => {
    await deliver()
    expect(getUnopenableArchivePrompt()?.event).toEqual(question)
    await makeUnopenableArchiveAnyway()
    expect(answerUnopenableArchive).toHaveBeenCalledWith('op-1', 'make_anyway')
    expect(getUnopenableArchivePrompt()).toBeNull()
  })

  it('makes a zip when the person says so', async () => {
    await deliver()
    await makeZipInstead()
    expect(answerUnopenableArchive).toHaveBeenCalledWith('op-1', 'make_zip')
    expect(getUnopenableArchivePrompt()).toBeNull()
  })

  it('takes a no as the ordinary cancel', async () => {
    await deliver()
    await cancelUnopenableArchivePrompt()
    expect(cancelOperation).toHaveBeenCalledWith('op-1')
    expect(answerUnopenableArchive).not.toHaveBeenCalled()
    expect(getUnopenableArchivePrompt()).toBeNull()
  })

  it('asks over the compress’s own progress dialog, which would otherwise hold it forever', async () => {
    foreground = 'op-1'
    markDialogOpen('transfer-progress')
    await deliver()
    expect(getUnopenableArchivePrompt()).not.toBeNull()
  })

  it('waits behind any other dialog, and says quietly that it’s waiting', async () => {
    markDialogOpen('transfer-confirmation')
    await deliver()
    expect(getUnopenableArchivePrompt()).toBeNull()
    expect(addToast).toHaveBeenCalledWith(expect.any(String), expect.objectContaining({ level: 'info' }))

    markDialogClosed('transfer-confirmation')
    for (let i = 0; i < 25; i++) await Promise.resolve()
    flushSync()
    expect(getUnopenableArchivePrompt()).not.toBeNull()
  })
})
