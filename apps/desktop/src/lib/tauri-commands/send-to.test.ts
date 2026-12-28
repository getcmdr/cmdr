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
    openWithMenuOffered: vi.fn(),
    openWithMenuRemembered: vi.fn(),
    openWithMenuApps: vi.fn(),
    openWithMenuPick: vi.fn(),
    openWithMenuPickOther: vi.fn(),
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
import type { OpenWithMenuApps, OpenWithMenuRows, RuleApp, SendToList, SendToView } from '#lib/ipc/bindings.js'
import {
  onSendToChanged,
  openWithMenuApps,
  openWithMenuOffered,
  openWithMenuPick,
  openWithMenuPickOther,
  openWithMenuRemembered,
  SendToRefused,
  sendToList,
  sendToRemove,
  sendToSetLetter,
} from './send-to'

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

describe('the "Open with" menu wrappers', () => {
  const rows: OpenWithMenuRows = { paths: ['/tmp/a.txt', '/tmp/b.txt'], listingId: 'listing-1', holdAFolder: false }

  it('asks about the very rows the menu went up over', async () => {
    const offered: OpenWithMenuApps = { suggested: [], holdAFolder: false }
    vi.mocked(commands.openWithMenuOffered).mockResolvedValueOnce(true)
    vi.mocked(commands.openWithMenuApps).mockResolvedValueOnce(offered)
    expect(await openWithMenuOffered(rows)).toBe(true)
    expect(await openWithMenuApps(rows)).toEqual(offered)
    expect(commands.openWithMenuOffered).toHaveBeenCalledWith(rows)
    expect(commands.openWithMenuApps).toHaveBeenCalledWith(rows)
  })

  it('answers the remembered apps with the revision', async () => {
    vi.mocked(commands.openWithMenuRemembered).mockResolvedValueOnce(listed)
    expect(await openWithMenuRemembered()).toEqual(listed)
  })

  it('hands a pick its app and rows, and answers how it went', async () => {
    vi.mocked(commands.openWithMenuPick).mockResolvedValueOnce('notInstalled')
    vi.mocked(commands.openWithMenuPickOther).mockResolvedValueOnce('cancelled')
    expect(await openWithMenuPick(editor, rows)).toBe('notInstalled')
    expect(await openWithMenuPickOther(rows)).toBe('cancelled')
    expect(commands.openWithMenuPick).toHaveBeenCalledWith(editor, rows)
    expect(commands.openWithMenuPickOther).toHaveBeenCalledWith(rows)
  })
})
