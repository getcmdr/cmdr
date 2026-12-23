/**
 * How a person hears that an item a batch rename had left hidden has a name again: the main window
 * drains the backend's queue at start and on each nudge, and says one sentence per item, once.
 */

import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { RenamedItemBack } from '#lib/ipc/bindings.js'

/** Only the fields these cells assert on; the real options type is wider. */
type ToastOptions = { level: string; dismissal: string; id: string }

const { addToast, takeRenamedItemsBack } = vi.hoisted(() => ({
  addToast: vi.fn<(message: string, options: ToastOptions) => string>(),
  takeRenamedItemsBack: vi.fn<() => Promise<RenamedItemBack[]>>(),
}))
vi.mock('#lib/ui/toast/index.js', () => ({ addToast }))

let nudge: () => void
const unlisten = vi.fn()
vi.mock('#lib/tauri-commands/index.js', () => ({
  takeRenamedItemsBack,
  onRenamedItemsBackQueued: (handler: () => void) => {
    nudge = handler
    return Promise.resolve(unlisten)
  },
}))

import { startRenamedItemsBackNotices } from './renamed-items-back'

const messages = () => addToast.mock.calls.map(([message]) => message)

beforeEach(() => {
  vi.clearAllMocks()
  takeRenamedItemsBack.mockResolvedValue([])
})

describe('the notice about an item a rename had left hidden', () => {
  it('says what launch found, before this window was there to hear it', async () => {
    takeRenamedItemsBack.mockResolvedValueOnce([
      { nameBefore: 'Phötos', nameNow: 'Phötos' },
      { nameBefore: 'a.txt', nameNow: 'a (recovered).txt' },
    ])

    await startRenamedItemsBackNotices()

    expect(messages()).toHaveLength(2)
    expect(messages()[0].match(/Phötos/g)).toHaveLength(1)
    expect(messages()[1]).toContain('a.txt')
    expect(messages()[1]).toContain('a (recovered).txt')
  })

  it('stays until dismissed, each item in a toast of its own', async () => {
    const item = { nameBefore: 'a', nameNow: 'a' }
    takeRenamedItemsBack.mockResolvedValueOnce([item, item])

    await startRenamedItemsBackNotices()

    const options = addToast.mock.calls.map(([, toast]) => toast)
    expect(options).toMatchObject([
      { level: 'info', dismissal: 'persistent' },
      { level: 'info', dismissal: 'persistent' },
    ])
    expect(options[0].id).not.toBe(options[1].id)
  })

  it('says one found later when the nudge arrives, and nothing when the queue is empty', async () => {
    await startRenamedItemsBackNotices()
    nudge()
    await vi.waitFor(() => {
      expect(takeRenamedItemsBack).toHaveBeenCalledTimes(2)
    })
    expect(addToast).not.toHaveBeenCalled()

    takeRenamedItemsBack.mockResolvedValueOnce([{ nameBefore: 'a', nameNow: 'b' }])
    nudge()
    await vi.waitFor(() => {
      expect(addToast).toHaveBeenCalledTimes(1)
    })
  })

  it('hands back the unsubscribe it was given', async () => {
    const stop = await startRenamedItemsBackNotices()
    stop()
    expect(unlisten).toHaveBeenCalled()
  })
})
