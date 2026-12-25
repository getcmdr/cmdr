import { describe, expect, it } from 'vitest'
import { parseShard, sliceProblems, type TestList, testsIn } from './e2e-slices-lib.ts'

const tests = (...ids: string[]): TestList => new Map(ids.map((id) => [id, `${id}.spec.ts: ${id}`]))
const suite = tests('a', 'b', 'c', 'd')
const good = { suite, slices: [tests('a', 'b'), tests('c', 'd')], current: 1, ran: tests('a', 'b') }

describe('sliceProblems', () => {
  it('has nothing to say when every test sits in one slice, however uneven, and this one ran', () => {
    expect(sliceProblems(good)).toEqual([])
    expect(sliceProblems({ ...good, slices: [tests('a'), tests('b', 'c', 'd')], ran: tests('a') })).toEqual([])
  })

  it('names the tests no slice holds, though no slice is empty', () => {
    expect(sliceProblems({ ...good, slices: [tests('a', 'b'), tests('c')] })).toEqual([
      'Tests in no slice: 1 (first: d.spec.ts: d)',
    ])
  })

  it('names the tests two slices hold', () => {
    expect(sliceProblems({ ...good, slices: [tests('a', 'b'), tests('b', 'c', 'd')] })).toEqual([
      'Tests in more than one slice: 1 (first: b.spec.ts: b)',
    ])
  })

  it('refuses an empty slice and an empty suite', () => {
    expect(sliceProblems({ ...good, slices: [tests('a', 'b', 'c', 'd'), tests()], ran: suite })).toEqual([
      'Slice 2 holds no test.',
    ])
    expect(sliceProblems({ suite: tests(), slices: [], current: 1, ran: tests() })).toEqual([
      'The suite lists no test.',
    ])
  })

  it('names the tests of this slice that its run left out', () => {
    expect(sliceProblems({ ...good, ran: tests('a') })).toEqual([
      'Tests of slice 1 that are missing from its run: 1 (first: b.spec.ts: b)',
    ])
  })
})

describe('testsIn', () => {
  it('finds the tests of nested suites', () => {
    const spec = (id: string) => ({ id, title: `does ${id}`, file: 'x.spec.ts' })
    expect(testsIn({ suites: [{ specs: [spec('a')], suites: [{ suites: [{ specs: [spec('b')] }] }] }] })).toEqual(
      new Map([
        ['a', 'x.spec.ts: does a'],
        ['b', 'x.spec.ts: does b'],
      ]),
    )
  })
})

describe('parseShard', () => {
  it('reads i/n and refuses anything else', () => {
    expect(parseShard('2/4')).toEqual({ current: 2, total: 4 })
    for (const bad of ['5/4', '0/4', '2', 'a/b', '']) expect(() => parseShard(bad)).toThrow()
  })
})
