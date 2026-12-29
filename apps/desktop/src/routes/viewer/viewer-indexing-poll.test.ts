/** The status poll while an index is built, and an answer that outlives the file it was about. */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { createIndexingPoll } from './viewer-indexing-poll'

const { statusMock } = vi.hoisted(() => ({ statusMock: vi.fn() }))

vi.mock('#lib/tauri-commands/index.js', () => ({ viewerGetStatus: statusMock }))

const indexing = {
  backendType: 'byteSeek',
  isIndexing: true,
  totalRows: { kind: 'estimated', rows: 10 },
  totalLines: null,
}
const done = { backendType: 'lineIndex', isIndexing: false, totalRows: { kind: 'exact', rows: 99 }, totalLines: 99 }

beforeEach(() => {
  vi.useFakeTimers()
  statusMock.mockReset()
})

afterEach(() => {
  vi.useRealTimers()
})

describe('createIndexingPoll going on to another file', () => {
  /** A poll out for file `a` when the window goes on to `b`, which is indexing too. */
  async function goOnMidPoll() {
    let settle = { resolve: (_: unknown) => {}, reject: (_: unknown) => {} }
    statusMock.mockImplementationOnce(
      () =>
        new Promise((resolve, reject) => {
          settle = { resolve, reject }
        }),
    )
    statusMock.mockResolvedValue(indexing)
    let sessionId = 'a'
    const onStatus = vi.fn()
    const poll = createIndexingPoll({ getSessionId: () => sessionId, onStatus })
    poll.start()
    await vi.advanceTimersByTimeAsync(500)
    poll.stop()
    sessionId = 'b'
    poll.start()
    return { poll, onStatus, settle }
  }

  it('ignores the last file’s answer, and keeps asking about the new one', async () => {
    const { poll, onStatus, settle } = await goOnMidPoll()

    settle.resolve(done)
    await vi.advanceTimersByTimeAsync(0)
    expect(onStatus).not.toHaveBeenCalled()

    await vi.advanceTimersByTimeAsync(500)
    expect(statusMock).toHaveBeenLastCalledWith('b')
    expect(onStatus).toHaveBeenCalledOnce()
    poll.stop()
  })

  it('keeps asking about the new file when the last one’s session is gone', async () => {
    const { poll, onStatus, settle } = await goOnMidPoll()

    settle.reject(new Error('closed'))
    await vi.advanceTimersByTimeAsync(500)

    expect(onStatus).toHaveBeenCalledOnce()
    poll.stop()
  })
})
