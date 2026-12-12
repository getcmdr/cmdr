/**
 * Comparing a clash's files, as the session holds it (`operation-session-compare.svelte.ts`):
 * one status per operation that always names its clash, a stale word dropped, a
 * verdict final, a refusal typed, and nothing thrown.
 */

import { describe, it, expect, vi, beforeEach } from 'vitest'
import type { CompareRefusal, ConflictCompareStatus } from '#lib/tauri-commands/index.js'

type CompareAnswer = { status: 'ok'; data: { totalBytes: number | null } } | { status: 'error'; error: CompareRefusal }

const { ipc } = vi.hoisted(() => ({
  ipc: {
    compareWriteConflict: vi.fn<(operationId: string, conflictId: number) => Promise<CompareAnswer>>(),
    cancelWriteConflictCompare: vi.fn<(operationId: string, conflictId: number) => Promise<boolean>>(),
    pendingWriteConflictCompare: vi.fn<(operationId: string) => Promise<ConflictCompareStatus | null>>(),
  },
}))

vi.mock('#lib/tauri-commands/index.js', () => ipc)

import { createConflictCompareState, type ConflictCompareState } from './operation-session-compare.svelte'

function harness(): { state: ConflictCompareState; dispose: () => void } {
  let state!: ConflictCompareState
  const dispose = $effect.root(() => {
    state = createConflictCompareState('op-1')
  })
  return { state, dispose }
}

function progress(conflictId: number, bytesCompared: number, totalBytes: number | null = 1_000) {
  return { operationId: 'op-1', conflictId, bytesCompared, totalBytes }
}

beforeEach(() => {
  ipc.compareWriteConflict.mockReset()
  ipc.cancelWriteConflictCompare.mockReset()
  ipc.pendingWriteConflictCompare.mockReset()
  ipc.compareWriteConflict.mockResolvedValue({ status: 'ok', data: { totalBytes: 1_000 } })
  ipc.cancelWriteConflictCompare.mockResolvedValue(true)
  ipc.pendingWriteConflictCompare.mockResolvedValue(null)
})

describe('starting a comparison', () => {
  it('shows a run from zero for the clash it names, with the total the backend gave', async () => {
    const { state, dispose } = harness()

    expect(await state.compareConflict(3)).toBe('started')

    expect(ipc.compareWriteConflict).toHaveBeenCalledWith('op-1', 3)
    expect(state.conflictCompare).toEqual({ conflictId: 3, bytesCompared: 0, totalBytes: 1_000, verdict: null })
    dispose()
  })

  it('keeps a verdict the events brought before the reply did (a small file is one tick)', async () => {
    const { state, dispose } = harness()
    let answer!: (value: CompareAnswer) => void
    ipc.compareWriteConflict.mockReturnValue(
      new Promise((resolve) => {
        answer = resolve
      }),
    )

    const started = state.compareConflict(3)
    state.applyCompared({ operationId: 'op-1', conflictId: 3, verdict: { type: 'same' } })
    answer({ status: 'ok', data: { totalBytes: 10 } })

    expect(await started).toBe('started')
    expect(state.conflictCompare?.verdict).toEqual({ type: 'same' })
    dispose()
  })

  it('answers a refusal typed, and changes nothing', async () => {
    const { state, dispose } = harness()
    ipc.compareWriteConflict.mockResolvedValue({ status: 'error', error: 'not_comparable' })

    expect(await state.compareConflict(3)).toBe('not_comparable')

    expect(state.conflictCompare).toBeNull()
    expect(ipc.pendingWriteConflictCompare).not.toHaveBeenCalled()
    dispose()
  })

  it('shows the run another surface started when it is already running', async () => {
    const { state, dispose } = harness()
    ipc.compareWriteConflict.mockResolvedValue({ status: 'error', error: 'already_running' })
    ipc.pendingWriteConflictCompare.mockResolvedValue({
      conflictId: 3,
      bytesCompared: 600,
      totalBytes: 1_000,
      verdict: null,
    })

    expect(await state.compareConflict(3)).toBe('already_running')

    expect(state.conflictCompare).toEqual({ conflictId: 3, bytesCompared: 600, totalBytes: 1_000, verdict: null })
    dispose()
  })

  it('answers `null` and throws nothing when the request never landed', async () => {
    const { state, dispose } = harness()
    ipc.compareWriteConflict.mockRejectedValue(new Error('no such command'))

    expect(await state.compareConflict(3)).toBeNull()
    expect(state.conflictCompare).toBeNull()
    dispose()
  })
})

describe('the events', () => {
  it('follow the run and then settle it, keeping the last progress', () => {
    const { state, dispose } = harness()

    state.applyProgress(progress(3, 400))
    expect(state.conflictCompare).toEqual({ conflictId: 3, bytesCompared: 400, totalBytes: 1_000, verdict: null })

    state.applyCompared({ operationId: 'op-1', conflictId: 3, verdict: { type: 'differs' } })
    expect(state.conflictCompare).toEqual({
      conflictId: 3,
      bytesCompared: 400,
      totalBytes: 1_000,
      verdict: { type: 'differs' },
    })
    dispose()
  })

  it('drop a word about an OLDER clash, so the last clash never paints the next', () => {
    const { state, dispose } = harness()
    state.applyProgress(progress(4, 100))

    state.applyCompared({ operationId: 'op-1', conflictId: 3, verdict: { type: 'same' } })
    state.applyProgress(progress(3, 900))

    expect(state.conflictCompare).toEqual({ conflictId: 4, bytesCompared: 100, totalBytes: 1_000, verdict: null })
    dispose()
  })

  it('never let a late tick take a verdict back', () => {
    const { state, dispose } = harness()
    state.applyCompared({ operationId: 'op-1', conflictId: 3, verdict: { type: 'same' } })

    state.applyProgress(progress(3, 999))

    expect(state.conflictCompare?.verdict).toEqual({ type: 'same' })
    dispose()
  })

  it('let a new run replace a stop, which is not an answer', () => {
    const { state, dispose } = harness()
    state.applyCompared({ operationId: 'op-1', conflictId: 3, verdict: { type: 'cancelled' } })

    state.applyProgress(progress(3, 50))

    expect(state.conflictCompare).toEqual({ conflictId: 3, bytesCompared: 50, totalBytes: 1_000, verdict: null })
    dispose()
  })

  it('take a newer clash’s word over a settled older one', () => {
    const { state, dispose } = harness()
    state.applyCompared({ operationId: 'op-1', conflictId: 3, verdict: { type: 'same' } })

    state.applyProgress(progress(4, 10))

    expect(state.conflictCompare?.conflictId).toBe(4)
    dispose()
  })
})

describe('stopping and syncing', () => {
  it('stops the run it names; the verdict follows on the event', async () => {
    const { state, dispose } = harness()
    state.applyProgress(progress(3, 100))

    expect(await state.cancelConflictCompare(3)).toBe(true)

    expect(ipc.cancelWriteConflictCompare).toHaveBeenCalledWith('op-1', 3)
    expect(ipc.pendingWriteConflictCompare).not.toHaveBeenCalled()
    expect(state.conflictCompare?.verdict).toBeNull()
    dispose()
  })

  it('asks where it stands when nothing was running, instead of guessing', async () => {
    const { state, dispose } = harness()
    state.applyProgress(progress(3, 100))
    ipc.cancelWriteConflictCompare.mockResolvedValue(false)
    ipc.pendingWriteConflictCompare.mockResolvedValue({
      conflictId: 3,
      bytesCompared: 1_000,
      totalBytes: 1_000,
      verdict: { type: 'same' },
    })

    expect(await state.cancelConflictCompare(3)).toBe(false)

    expect(state.conflictCompare?.verdict).toEqual({ type: 'same' })
    dispose()
  })

  it('answers `false` and throws nothing when the stop never landed', async () => {
    const { state, dispose } = harness()
    ipc.cancelWriteConflictCompare.mockRejectedValue(new Error('gone'))

    expect(await state.cancelConflictCompare(3)).toBe(false)
    dispose()
  })

  it('seeds a view that arrived after the events, and swallows a failed read', async () => {
    const { state, dispose } = harness()
    ipc.pendingWriteConflictCompare.mockResolvedValueOnce({
      conflictId: 5,
      bytesCompared: 20,
      totalBytes: null,
      verdict: null,
    })
    await state.syncConflictCompare()
    expect(state.conflictCompare).toEqual({ conflictId: 5, bytesCompared: 20, totalBytes: null, verdict: null })

    ipc.pendingWriteConflictCompare.mockRejectedValueOnce(new Error('gone'))
    await expect(state.syncConflictCompare()).resolves.toBeUndefined()
    expect(state.conflictCompare?.conflictId).toBe(5)
    dispose()
  })
})
