import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { CompletionAsk, PathCompletion } from '#lib/ipc/bindings.js'
import { ANSWER_LIMIT_MS, createPathCompletion, LOOKING_AFTER_MS } from './path-completion.svelte'

type Answered = (value: PathCompletion) => void

const several = (text: string, names: string[], typable = true): PathCompletion => ({
  kind: 'several',
  text,
  folders: names.map((name) => ({
    path: `/home/test_user_1/${name}`,
    name: [{ text: name, matched: false }],
    text: typable ? `~/${name}/` : null,
  })),
  total: names.length,
})

describe('Tab between a key and its answer', () => {
  let asked: { text: string; how: CompletionAsk; question: string; answer: Answered }[]
  let calls: string[]

  function box() {
    const completion = createPathCompletion({
      ask: ({ text, how, question }) =>
        new Promise((answer) => {
          asked.push({ text, how, question, answer })
        }),
      stop: (question) => calls.push(`stop ${String(asked.findIndex((one) => one.question === question))}`),
      fill: (text) => {
        calls.push(`fill ${text}`)
        completion.typed(text)
      },
      moveOn: () => calls.push('move on'),
      onListGone: () => calls.push('list gone'),
    })
    return completion
  }
  const settle = () => vi.advanceTimersByTimeAsync(0)
  const names = (completion: ReturnType<typeof box>) => completion.folders.map((folder) => folder.name[0].text)

  beforeEach(() => {
    vi.useFakeTimers()
    asked = []
    calls = []
  })
  afterEach(() => {
    vi.useRealTimers()
  })

  it('fills in once, then asks about the new text', async () => {
    const completion = box()
    completion.typed('~/doc')
    completion.tab()
    asked[0].answer({ kind: 'filled', text: '~/Documents/' })
    await settle()
    expect(calls).toEqual(['stop 0', 'fill ~/Documents/'])
    completion.tab()
    expect(asked[1]).toMatchObject({ text: '~/Documents/', how: 'fill' })
  })

  it('takes one Tab at a time: the second one during a wait is the dialog’s', () => {
    const completion = box()
    completion.typed('~/d')
    expect(completion.takesTab).toBe(true)
    completion.tab()
    expect(completion.takesTab).toBe(false)
    // The focus left the box.
    completion.left()
    expect(calls).toEqual(['stop 0'])
  })

  it('leaves with the next Tab once a list has nothing more to fill in', async () => {
    const completion = box()
    completion.typed('~/d')
    completion.tab()
    asked[0].answer(several('~/Do', ['Documents', 'Downloads']))
    await settle()
    expect(names(completion)).toEqual(['Documents', 'Downloads'])
    expect(completion.stale).toBe(false)
    expect(completion.takesTab).toBe(false)

    // A letter more can be enough again.
    completion.typed('~/Dow')
    expect(completion.stale).toBe(true)
    expect(completion.takesTab).toBe(true)
  })

  it('leaving the box keeps a list that’s up', async () => {
    const completion = box()
    completion.typed('~/d')
    completion.tab()
    asked[0].answer(several('~/d', ['a', 'b']))
    await settle()
    completion.left()
    expect(names(completion)).toEqual(['a', 'b'])
    expect(calls).toEqual([])
  })

  it('narrows in the same folder alone', async () => {
    const completion = box()
    completion.typed('~/')
    completion.tab()
    asked[0].answer(several('~/', ['Documents', 'Downloads', 'Music']))
    await settle()
    completion.typed('~/d')
    expect(asked[1]).toMatchObject({ text: '~/d', how: 'narrow' })
    // ❗ The backend narrows from what it holds for the question, so it isn't stopped.
    expect(calls).toEqual([])
    asked[1].answer(several('~/d', ['Documents', 'Downloads']))
    await settle()
    expect(names(completion)).toEqual(['Documents', 'Downloads'])

    completion.typed('~/d/')
    expect(names(completion)).toEqual([])
    expect(asked).toHaveLength(2)
    expect(calls).toEqual(['stop 1'])
  })

  it('drops an answer to older text, and takes the list away when nothing is left', async () => {
    const completion = box()
    completion.typed('~/')
    completion.tab()
    asked[0].answer(several('~/', ['Documents', 'Music']))
    await settle()
    completion.typed('~/d')
    completion.typed('~/dx')
    asked[1].answer(several('~/d', ['Documents']))
    await settle()
    expect(names(completion)).toEqual(['Documents', 'Music'])
    asked[2].answer({ kind: 'nothing' })
    await settle()
    expect(names(completion)).toEqual([])
    expect(calls).toEqual(['stop 2', 'list gone'])
    // Tab may look again: the folder can be new.
    expect(completion.takesTab).toBe(true)
  })

  it('goes around with ↑ and ↓, and moves nothing while the rows are older', async () => {
    const completion = box()
    completion.typed('~/')
    completion.tab()
    asked[0].answer(several('~/', ['a', 'b', 'c']))
    await settle()
    expect(completion.selection).toBe(null)
    const steps: [number, number][] = [
      [1, 0],
      [-1, 2],
      [1, 0],
      [9, 2],
      [-9, 0],
    ]
    for (const [by, to] of steps) {
      completion.move(by)
      expect(completion.selection).toBe(to)
    }
    completion.typed('~/a')
    completion.move(1)
    expect(completion.selection).toBe(null)
  })

  it('fills in the picked row without asking, and leaves on one nobody can type', async () => {
    const completion = box()
    completion.typed('~/')
    completion.tab()
    asked[0].answer(several('~/', ['a', 'b']))
    await settle()
    completion.move(1)
    completion.tab()
    expect(asked).toHaveLength(1)
    expect(calls).toEqual(['stop 0', 'fill ~/a/'])

    completion.typed('~/')
    completion.tab()
    asked[1].answer(several('~/', ['a', 'b'], false))
    await settle()
    completion.move(1)
    expect(completion.takesTab).toBe(false)
  })

  it('moves on when nothing fits, and leaves that text alone from then on', async () => {
    const completion = box()
    completion.typed('~/x')
    completion.tab()
    asked[0].answer({ kind: 'nothing' })
    await settle()
    expect(calls).toEqual(['stop 0', 'move on'])
    expect(completion.takesTab).toBe(false)
    completion.typed('~/')
    expect(completion.takesTab).toBe(true)
  })

  it('says that it’s looking only after a moment, and that no answer came', async () => {
    const completion = box()
    completion.typed('~/x')
    completion.tab()
    expect(completion.looking).toBe(false)
    await vi.advanceTimersByTimeAsync(LOOKING_AFTER_MS)
    expect(completion.looking).toBe(true)
    // Not even the backend's own "no answer" came.
    await vi.advanceTimersByTimeAsync(ANSWER_LIMIT_MS)
    expect(completion.looking).toBe(false)
    expect(completion.unanswered).toBe(true)
    expect(completion.takesTab).toBe(false)
    expect(calls).toEqual(['stop 0'])
    completion.typed('~/xy')
    expect(completion.unanswered).toBe(false)
  })
})
