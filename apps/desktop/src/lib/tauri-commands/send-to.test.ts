/**
 * Tests for the "Send to" wrappers: a refused removal survives the throw as its typed reason,
 * the list answers empty when the backend can't, and a change hands over the whole new list.
 */

import { describe, it, expect, vi, beforeEach } from 'vitest'

const listeners = vi.hoisted(() => ({
  changed: undefined as undefined | ((event: { payload: unknown }) => void),
}))

vi.mock('#lib/ipc/bindings.js', () => ({
  commands: {
    sendToList: vi.fn(),
    sendToRemove: vi.fn(),
    sendToSetLetter: vi.fn(),
  },
  events: {
    sendToChanged: {
      listen: vi.fn((cb: (event: { payload: unknown }) => void) => {
        listeners.changed = cb
        return Promise.resolve(() => {})
      }),
    },
  },
}))

import { commands } from '#lib/ipc/bindings.js'
import type { RuleApp, SendToList, SendToView } from '#lib/ipc/bindings.js'
import { onSendToChanged, SendToRefused, sendToList, sendToRemove, sendToSetLetter } from './send-to'

const editor: RuleApp = {
  bundleId: 'com.example.editor',
  path: '/Applications/Test Editor.app',
  displayName: 'Test Editor',
}
const view: SendToView = { app: editor, status: { kind: 'found', path: editor.path }, icon: null, letter: null }
const listed: SendToList = { revision: 3, seq: 7, apps: [view] }

beforeEach(() => {
  vi.clearAllMocks()
})

describe('send-to wrappers', () => {
  it('lists the apps the backend answers, with the revision', async () => {
    vi.mocked(commands.sendToList).mockResolvedValueOnce(listed)
    expect(await sendToList()).toEqual(listed)
  })

  it('rejects when the backend can’t answer, so a caller can tell that from no apps', async () => {
    vi.mocked(commands.sendToList).mockRejectedValueOnce(new Error('test: backend unavailable'))
    await expect(sendToList()).rejects.toThrow('test: backend unavailable')
  })

  it('removes by the app, answering the list after', async () => {
    vi.mocked(commands.sendToRemove).mockResolvedValueOnce({ status: 'ok', data: { revision: 4, seq: 8, apps: [] } })
    expect(await sendToRemove(editor)).toEqual({ revision: 4, seq: 8, apps: [] })
    expect(commands.sendToRemove).toHaveBeenCalledWith(editor)
  })

  it('throws a refused removal with its typed reason', async () => {
    vi.mocked(commands.sendToRemove).mockResolvedValueOnce({ status: 'error', error: { kind: 'notListed' } })
    const caught: unknown = await sendToRemove(editor).catch((error: unknown) => error)
    expect(caught).toBeInstanceOf(SendToRefused)
    expect((caught as SendToRefused).failure).toEqual({ kind: 'notListed' })
  })

  it('throws a refused letter with its typed reason', async () => {
    vi.mocked(commands.sendToSetLetter).mockResolvedValueOnce({ status: 'error', error: { kind: 'notALetter' } })
    const caught: unknown = await sendToSetLetter(editor, '7').catch((error: unknown) => error)
    expect((caught as SendToRefused).failure).toEqual({ kind: 'notALetter' })
    expect(commands.sendToSetLetter).toHaveBeenCalledWith(editor, '7')
  })

  it('hands over the whole new list, with its revision, on a change', async () => {
    const handler = vi.fn()
    await onSendToChanged(handler)
    listeners.changed?.({ payload: { list: listed } })
    expect(handler).toHaveBeenCalledWith(listed)
  })
})
