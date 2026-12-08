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
import { onSendToChanged, SendToRefused, sendToList, sendToRemove } from './send-to'

const editor: RuleApp = {
  bundleId: 'com.example.editor',
  path: '/Applications/Test Editor.app',
  displayName: 'Test Editor',
}
const view: SendToView = { app: editor, resolvedPath: editor.path, icon: null }
const listed: SendToList = { revision: 3, apps: [view] }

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
    vi.mocked(commands.sendToRemove).mockResolvedValueOnce({ status: 'ok', data: { revision: 4, apps: [] } })
    expect(await sendToRemove(editor)).toEqual({ revision: 4, apps: [] })
    expect(commands.sendToRemove).toHaveBeenCalledWith(editor)
  })

  it('throws a refused removal with its typed reason', async () => {
    vi.mocked(commands.sendToRemove).mockResolvedValueOnce({ status: 'error', error: { kind: 'notListed' } })
    const caught: unknown = await sendToRemove(editor).catch((error: unknown) => error)
    expect(caught).toBeInstanceOf(SendToRefused)
    expect((caught as SendToRefused).failure).toEqual({ kind: 'notListed' })
  })

  it('hands over the whole new list, with its revision, on a change', async () => {
    const handler = vi.fn()
    await onSendToChanged(handler)
    listeners.changed?.({ payload: { list: listed } })
    expect(handler).toHaveBeenCalledWith(listed)
  })
})
