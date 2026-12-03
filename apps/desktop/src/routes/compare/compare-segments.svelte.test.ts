/**
 * The segment store: blocks asked once per axis, answers merged into one list in file order
 * whichever axis fetched them, a short answer walked on, a re-layout drops stale answers.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest'

const getSegments = vi.hoisted(() => vi.fn())

vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  compareGetSegments: getSegments,
}))

import type { CompareAxis } from '#lib/tauri-commands/index.js'
import { answerSegments, fakeDiff } from './compare-test-fixtures'
import { createCompareSegments, SEGMENT_BLOCK } from './compare-segments.svelte'

const diff = fakeDiff([
  { kind: 'equal', left: 1500, right: 1500 },
  { kind: 'inserted', left: 0, right: 3 },
  { kind: 'equal', left: 600, right: 600 },
  { kind: 'modified', left: 4, right: 2 },
  { kind: 'equal', left: 10, right: 10 },
])

const settle = () => new Promise((resolve) => setTimeout(resolve, 0))

beforeEach(() => {
  getSegments.mockReset()
  getSegments.mockImplementation((_s: string, axis: CompareAxis, from: number, to: number) =>
    answerSegments(diff, axis, from, to),
  )
})

describe('createCompareSegments', () => {
  it('asks for each block once and serves the segments in file order', async () => {
    const store = createCompareSegments({ getSessionId: () => 'session_1', getAlignedRows: () => 10_000 })

    store.want('left', 0, 1200, diff.layout.leftRows)
    store.want('left', 10, 900, diff.layout.leftRows)
    await settle()

    expect(getSegments).toHaveBeenCalledTimes(2)
    expect(getSegments).toHaveBeenNthCalledWith(1, 'session_1', 'left', 0, SEGMENT_BLOCK)
    expect(store.segments.map((segment) => segment.kind)).toEqual(['equal', 'inserted', 'equal', 'modified'])
  })

  it('merges what different axes fetched into one list without duplicates', async () => {
    const store = createCompareSegments({ getSessionId: () => 'session_1', getAlignedRows: () => 10_000 })

    await store.ensure('right', 2000, 2105, diff.layout.rightRows)
    await store.ensure('aligned', 2100, 2110, diff.layout.alignedRows)
    await store.ensure('left', 1400, 1600, diff.layout.leftRows)

    const kinds = store.segments.map((segment) => segment.kind)
    expect(kinds).toEqual(['equal', 'inserted', 'equal', 'modified', 'equal'])
    expect(store.changeSegment(2)?.kind).toBe('modified')
  })

  it('walks on from how far a short answer reached', async () => {
    getSegments
      .mockResolvedValueOnce({ axis: 'left', segments: [diff.segments[0]] })
      .mockImplementation((_s: string, axis: CompareAxis, from: number, to: number) =>
        answerSegments(diff, axis, from, to),
      )
    const store = createCompareSegments({ getSessionId: () => 'session_1', getAlignedRows: () => 10_000 })

    await store.ensure('left', 1000, 1001, diff.layout.leftRows)

    expect(getSegments.mock.calls.map((call: unknown[]) => call[2])).toEqual([1000, 1500])
  })

  it('stops on an empty answer', async () => {
    getSegments.mockResolvedValue({ axis: 'left', segments: [] })
    const store = createCompareSegments({ getSessionId: () => 'session_1', getAlignedRows: () => 10_000 })

    await store.ensure('left', 0, 10, diff.layout.leftRows)

    expect(getSegments).toHaveBeenCalledTimes(1)
    expect(store.segments).toEqual([])
  })

  it('drops an answer from before a reset', async () => {
    let release: (value: unknown) => void = () => undefined
    getSegments.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          release = resolve
        }),
    )
    const store = createCompareSegments({ getSessionId: () => 'session_1', getAlignedRows: () => 10_000 })
    store.want('left', 0, 10, diff.layout.leftRows)

    store.reset()
    release({ axis: 'left', segments: diff.segments })
    await settle()

    expect(store.segments).toEqual([])
  })

  it('stops after a failure until retried', async () => {
    getSegments.mockRejectedValueOnce(new Error('timedOut'))
    const store = createCompareSegments({ getSessionId: () => 'session_1', getAlignedRows: () => 10_000 })

    store.want('left', 0, 10, diff.layout.leftRows)
    await settle()
    expect(store.failed).toBe(true)
    store.want('left', 0, 10, diff.layout.leftRows)
    expect(getSegments).toHaveBeenCalledTimes(1)

    store.retry()
    store.want('left', 0, 10, diff.layout.leftRows)
    await settle()
    expect(store.segments.length).toBeGreaterThan(0)
  })
})
