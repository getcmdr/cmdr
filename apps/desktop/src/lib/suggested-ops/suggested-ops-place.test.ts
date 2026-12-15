/**
 * Where the AI suggestions dialog was (#1929): the remembered row resolves back to a row of the
 * group as it is now, by path first, then its old index, then the nearest row that's left.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'

const disk = vi.hoisted(() => {
  const state: { place: unknown; saves: number } = { place: null, saves: 0 }
  return state
})
vi.mock('#lib/app-status-store.js', () => ({
  loadSuggestedOpsPlace: vi.fn(() => Promise.resolve(disk.place ?? { activeGroupId: null, groups: {} })),
  saveSuggestedOpsPlace: vi.fn((place: unknown) => {
    disk.place = structuredClone(place)
    disk.saves++
    return Promise.resolve()
  }),
}))

import {
  _resetPlaceForTesting,
  cursorOf,
  flushPlaceSave,
  loadPlace,
  rememberScroll,
  rememberedPlace,
  resolveRememberedIndex,
  restoreCursor,
  setCursor,
  startPlaceRound,
} from './suggested-ops-place.svelte'

const held = (offset: number, paths: string[]) => ({ offset, ops: paths.map((sourcePath) => ({ sourcePath })) })

describe('resolveRememberedIndex', () => {
  it('lands on the remembered row when it is still at its index', () => {
    expect(resolveRememberedIndex({ path: '/d/b', index: 1 }, 3, held(0, ['/d/a', '/d/b', '/d/c']))).toBe(1)
  })

  it('follows the file when rows above it went', () => {
    expect(resolveRememberedIndex({ path: '/d/c', index: 2 }, 2, held(0, ['/d/b', '/d/c']))).toBe(1)
  })

  it('falls back to the nearest row when the file is gone', () => {
    expect(resolveRememberedIndex({ path: '/d/x', index: 1 }, 3, held(0, ['/d/a', '/d/b', '/d/c']))).toBe(1)
    expect(resolveRememberedIndex({ path: '/d/x', index: 9 }, 3, held(0, ['/d/a', '/d/b', '/d/c']))).toBe(2)
  })

  it('has no row in an empty group', () => {
    expect(resolveRememberedIndex({ path: '/d/a', index: 0 }, 0, held(0, []))).toBe(-1)
  })

  it('reads a window that starts past row zero', () => {
    expect(resolveRememberedIndex({ path: '/d/q', index: 250 }, 400, held(201, ['/d/p', '/d/q']))).toBe(202)
  })
})

describe('the remembered place', () => {
  beforeEach(() => {
    _resetPlaceForTesting()
    disk.place = null
    disk.saves = 0
  })

  it('round-trips a cursor and a scroll through a restart', async () => {
    await loadPlace()
    startPlaceRound()
    setCursor(7, 4, '/d/e')
    rememberScroll(7, 120)
    await flushPlaceSave([7])
    expect(disk.place).toEqual({ activeGroupId: 7, groups: { '7': { path: '/d/e', index: 4, scrollTop: 120 } } })

    _resetPlaceForTesting()
    await loadPlace()
    startPlaceRound()
    expect(rememberedPlace(7)).toEqual({ path: '/d/e', index: 4, scrollTop: 120 })
    expect(restoreCursor(7, 10, held(0, ['/d/a', '/d/b', '/d/c', '/d/d', '/d/e']))).toBe(4)
    expect(cursorOf(7)).toBe(4)
  })

  it('starts a group with no memory on its first row', async () => {
    await loadPlace()
    startPlaceRound()
    expect(cursorOf(3)).toBe(0)
    expect(restoreCursor(3, 5, held(0, ['/d/a']))).toBe(0)
  })

  it('forgets groups that are no longer waiting when it saves', async () => {
    await loadPlace()
    startPlaceRound()
    setCursor(1, 0, '/d/a')
    setCursor(2, 3, '/d/b')
    await flushPlaceSave([2])
    expect(disk.place).toEqual({ activeGroupId: 2, groups: { '2': { path: '/d/b', index: 3, scrollTop: 0 } } })
  })
})
