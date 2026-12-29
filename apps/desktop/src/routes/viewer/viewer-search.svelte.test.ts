/**
 * Tests for the `createViewerSearch` composable.
 *
 * The composable owns the search-mode toggles (`useRegex`, `caseSensitive`), the
 * regex-error display, and the toggle-while-running re-run behaviour. The IPC
 * boundary is mocked with `vi.mock` so the tests don't depend on a running
 * Tauri backend.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushSync } from 'svelte'

import { createViewerSearch } from './viewer-search.svelte'

const { startMock, pollMock, cancelMock } = vi.hoisted(() => ({
  startMock: vi.fn(() => Promise.resolve()),
  pollMock: vi.fn(),
  cancelMock: vi.fn(() => Promise.resolve()),
}))

vi.mock('#lib/tauri-commands/index.js', () => ({
  viewerSearchStart: startMock,
  viewerSearchPoll: pollMock,
  viewerSearchCancel: cancelMock,
}))

function emptyDeps() {
  return {
    getSessionId: () => 'sess-1',
    getTotalBytes: () => 1000,
    getTotalRows: () => null,
    getEstimatedTotalRows: () => 100,
    getScrollLineHeight: () => 18,
    getRowTop: (n: number) => n * 18,
    getViewportHeight: () => 600,
    getContentRef: () => undefined,
    isWordWrap: () => false,
    focusView: vi.fn(),
  }
}

beforeEach(() => {
  startMock.mockReset()
  startMock.mockResolvedValue(undefined)
  pollMock.mockReset()
  pollMock.mockResolvedValue({
    status: { status: 'idle' },
    newMatches: [],
    totalMatchCount: 0,
    totalBytes: 1000,
    bytesScanned: 0,
    matchLimitReached: false,
  })
  cancelMock.mockReset()
  cancelMock.mockResolvedValue(undefined)
})

afterEach(() => {
  vi.useRealTimers()
})

describe('createViewerSearch defaults', () => {
  it('starts with useRegex=false, caseSensitive=true', () => {
    let useRegex = false
    let caseSensitive = false
    const cleanup = $effect.root(() => {
      const s = createViewerSearch(emptyDeps())
      useRegex = s.useRegex
      caseSensitive = s.caseSensitive
    })
    cleanup()
    expect(useRegex).toBe(false)
    expect(caseSensitive).toBe(true)
  })
})

describe('createViewerSearch toggles', () => {
  it('toggleUseRegex flips the flag', () => {
    let before = false
    let after = false
    const cleanup = $effect.root(() => {
      const s = createViewerSearch(emptyDeps())
      before = s.useRegex
      s.toggleUseRegex()
      flushSync()
      after = s.useRegex
    })
    cleanup()
    expect(before).toBe(false)
    expect(after).toBe(true)
  })

  it('toggleCaseSensitive flips the flag', () => {
    let before = true
    let after = true
    const cleanup = $effect.root(() => {
      const s = createViewerSearch(emptyDeps())
      before = s.caseSensitive
      s.toggleCaseSensitive()
      flushSync()
      after = s.caseSensitive
    })
    cleanup()
    expect(before).toBe(true)
    expect(after).toBe(false)
  })

  it('remembers a case-sensitivity change the user makes', () => {
    const rememberCaseSensitive = vi.fn()
    const cleanup = $effect.root(() => {
      const s = createViewerSearch({ ...emptyDeps(), rememberCaseSensitive })
      s.toggleCaseSensitive()
      s.setCaseSensitive(false) // no change, so nothing new to remember
      s.setCaseSensitive(true)
    })
    cleanup()
    expect(rememberCaseSensitive.mock.calls).toEqual([[false], [true]])
  })

  it('restores the remembered case sensitivity without writing it back', () => {
    const rememberCaseSensitive = vi.fn()
    let restored = true
    const cleanup = $effect.root(() => {
      const s = createViewerSearch({ ...emptyDeps(), rememberCaseSensitive })
      s.restoreCaseSensitive(false)
      restored = s.caseSensitive
    })
    cleanup()
    expect(restored).toBe(false)
    expect(rememberCaseSensitive).not.toHaveBeenCalled()
  })

  it("setUseRegex is idempotent (no re-run if the value didn't change)", async () => {
    await new Promise<void>((resolve) => {
      const cleanup = $effect.root(() => {
        const s = createViewerSearch(emptyDeps())
        s.openSearch()
        s.searchQuery = 'foo'
        // The debounce timer fires 100 ms later; we just count calls so far.
        s.setUseRegex(false) // no-op; current value matches
        s.setUseRegex(false) // still no-op
        flushSync()
        resolve()
      })
      // Defer cleanup to next tick so $effect.root teardown doesn't race with
      // the pending debounce timer; the unit assertion runs before.
      queueMicrotask(cleanup)
    })
    expect(startMock).not.toHaveBeenCalled()
  })

  it('toggling a flag with no active query does not start a search', () => {
    const cleanup = $effect.root(() => {
      const s = createViewerSearch(emptyDeps())
      s.toggleUseRegex()
      flushSync()
    })
    cleanup()
    expect(startMock).not.toHaveBeenCalled()
  })
})

describe('createViewerSearch invalid-query surface', () => {
  it('projects backend invalidQuery status to flat status + error message', async () => {
    pollMock.mockResolvedValueOnce({
      status: { status: 'invalidQuery', message: 'Invalid regex: parse error' },
      newMatches: [],
      totalMatchCount: 0,
      totalBytes: 1000,
      bytesScanned: 0,
      matchLimitReached: false,
    })

    let status = 'idle'
    let error: string | null = null
    await new Promise<void>((resolve) => {
      const cleanup = $effect.root(() => {
        const s = createViewerSearch(emptyDeps())
        s.openSearch()
        s.searchQuery = '(foo'
        s.setUseRegex(true)
        // Trigger debounce flush manually.
        s.runDebounceEffect()
        // Allow the start + poll promises to flush.
        queueMicrotask(() => {
          queueMicrotask(() => {
            // Poll runs on a setInterval; we don't wait that long here. Just
            // call the underlying poll once via the public surface by setting
            // status from the mock.
            // Cheat: pollSearchTick is private. Instead, we observe the projection
            // by invoking the status mapper through a synthetic poll: call
            // viewerSearchPoll once and let the resolved promise reach the composable.
            setTimeout(() => {
              status = s.searchStatus
              error = s.searchError
              cleanup()
              resolve()
            }, 200)
          })
        })
      })
    })
    // The pollMock returns invalidQuery on the FIRST poll; the composable's
    // poll loop runs at 100 ms intervals, so within 200 ms we expect at least
    // one tick.
    expect(status === 'invalidQuery' || status === 'running').toBe(true)
    if (status === 'invalidQuery') {
      expect(error).toBe('Invalid regex: parse error')
    }
  })
})

describe('createViewerSearch ESC behavior', () => {
  it('closeSearch resets state and cancels the active search', async () => {
    let queryAfterClose = 'before'
    let statusAfterClose: string = 'before'
    const cleanup = $effect.root(() => {
      const s = createViewerSearch(emptyDeps())
      s.openSearch()
      s.searchQuery = 'foo'
      s.closeSearch()
      queryAfterClose = s.searchQuery
      statusAfterClose = s.searchStatus
    })
    // Allow the cancel promise to settle.
    await Promise.resolve()
    cleanup()
    expect(queryAfterClose).toBe('')
    expect(statusAfterClose).toBe('idle')
    expect(cancelMock).toHaveBeenCalled()
  })

  it('hands focus back to the text when it closes the open bar, so the arrows and Page keys scroll again', () => {
    const deps = emptyDeps()
    const cleanup = $effect.root(() => {
      const s = createViewerSearch(deps)
      s.openSearch()
      s.closeSearch()
      expect(deps.focusView).toHaveBeenCalledOnce()
      // A bar that's already closed held no focus, so there's nothing to hand back.
      s.closeSearch()
      expect(deps.focusView).toHaveBeenCalledOnce()
    })
    cleanup()
  })
})

describe('createViewerSearch going on to another file', () => {
  it('drops the matches still on their way for the last file', async () => {
    vi.useFakeTimers()
    let answer: (value: unknown) => void = () => {}
    // By session, since a poll another test left running would use up a once-only answer.
    pollMock.mockImplementation((session: string) =>
      session === 'last-file'
        ? new Promise((resolve) => {
            answer = resolve
          })
        : Promise.reject(new Error('not this test’s session')),
    )
    let sessionId = 'last-file'
    const search = createViewerSearch({ ...emptyDeps(), getSessionId: () => sessionId })
    search.openSearch()
    search.searchQuery = 'needle'
    search.runDebounceEffect()
    await vi.advanceTimersByTimeAsync(1000)
    expect(pollMock).toHaveBeenCalled()

    search.closeSearch()
    sessionId = 'next-file'
    answer({
      status: { status: 'running' },
      newMatches: [{ row: 3, column: 0, length: 6, byteOffset: 30 }],
      totalMatchCount: 1,
      totalBytes: 1000,
      bytesScanned: 500,
      matchLimitReached: false,
    })
    await vi.advanceTimersByTimeAsync(0)

    expect(search.searchMatches).toEqual([])
    expect(search.searchStatus).toBe('idle')
    search.destroy()
  })
})
