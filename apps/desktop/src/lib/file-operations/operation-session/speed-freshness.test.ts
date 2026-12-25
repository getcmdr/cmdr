import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import {
  createSpeedFreshness,
  FRESH_AFTER_MS,
  PACE_LIMIT_MS,
  PACE_MEMORY_MS,
  STANDSTILL_MS,
  type SpeedFreshness,
} from './speed-freshness'

let freshness: SpeedFreshness
let onChange: ReturnType<typeof vi.fn<(fresh: boolean) => void>>
let bytesDone = 0

beforeEach(() => {
  vi.useFakeTimers()
  onChange = vi.fn<(fresh: boolean) => void>()
  freshness = createSpeedFreshness(onChange)
  bytesDone = 0
})

afterEach(() => {
  freshness.stop()
  vi.useRealTimers()
})

/** A tick whose byte counter stands where the last one left it. */
function stillTick(stillForSeconds = 0): void {
  freshness.tick({ bytesDone, filesDone: 1, stillForSeconds })
}

function movingTick(): void {
  bytesDone += 100
  stillTick()
}

/** Ticks that all move, one every 200 ms, for `ms`. */
function moveFor(ms: number): void {
  for (let passed = 0; passed < ms; passed += 200) {
    vi.advanceTimersByTime(200)
    movingTick()
  }
}

/** One chunk after `gapMs`, the backend re-sending the still counters each second meanwhile. */
function chunkAfter(gapMs: number): void {
  for (let passed = 1000; passed < gapMs; passed += 1000) {
    vi.advanceTimersByTime(1000)
    stillTick(passed / 1000 - 1)
  }
  vi.advanceTimersByTime(gapMs % 1000 || 1000)
  movingTick()
}

describe('createSpeedFreshness', () => {
  it('keeps the numbers on a slow link that lands a chunk every six to ten seconds, after one fade', () => {
    movingTick()
    for (const gapMs of [6000, 10_000, 7000, 9500, 6000, 10_000, 8000, 10_000]) chunkAfter(gapMs)
    expect(onChange.mock.calls).toEqual([[false], [true]])
  })

  it('keeps them there too when each chunk arrives as a few quick ticks', () => {
    movingTick()
    for (let chunk = 0; chunk < 8; chunk++) {
      chunkAfter(8000)
      moveFor(600)
    }
    expect(onChange.mock.calls).toEqual([[false], [true]])
  })

  it('still lets go of them on a slow link that freezes', () => {
    movingTick()
    for (let chunk = 0; chunk < 4; chunk++) chunkAfter(8000)
    vi.advanceTimersByTime(PACE_LIMIT_MS - 1)
    expect(freshness.fresh).toBe(true)
    vi.advanceTimersByTime(1)
    expect(freshness.fresh).toBe(false)
    vi.advanceTimersByTime(20_000)
    // What came before the freeze is no pace any more.
    movingTick()
    expect(freshness.fresh).toBe(false)
  })

  it('goes back to five seconds once the link has sped up', () => {
    movingTick()
    for (let chunk = 0; chunk < 4; chunk++) chunkAfter(8000)
    moveFor(PACE_MEMORY_MS)
    expect(freshness.fresh).toBe(true)
    vi.advanceTimersByTime(STANDSTILL_MS)
    expect(freshness.fresh).toBe(false)
  })

  it('makes no pace of one long rest', () => {
    movingTick()
    chunkAfter(8000)
    moveFor(FRESH_AFTER_MS)
    expect(freshness.fresh).toBe(true)
    vi.advanceTimersByTime(STANDSTILL_MS)
    expect(freshness.fresh).toBe(false)
  })

  it('isn’t fooled by a tick still carrying the stillness from before a movement', () => {
    movingTick()
    for (let chunk = 0; chunk < 3; chunk++) chunkAfter(14_000)
    vi.advanceTimersByTime(200)
    stillTick(15)
    expect(freshness.fresh).toBe(true)
  })

  it('keeps no timer while the numbers are away or the operation is held', () => {
    movingTick()
    freshness.setHeld(true)
    expect(vi.getTimerCount()).toBe(0)
    freshness.setHeld(false)
    expect(freshness.fresh).toBe(false)
    expect(vi.getTimerCount()).toBe(0)
  })

  it('trusts the numbers from the first tick, and through a rest shorter than five seconds', () => {
    movingTick()
    vi.advanceTimersByTime(STANDSTILL_MS - 1)
    stillTick(4)
    expect(freshness.fresh).toBe(true)

    movingTick()
    vi.advanceTimersByTime(STANDSTILL_MS - 1)
    expect(freshness.fresh).toBe(true)
    expect(onChange).not.toHaveBeenCalled()
  })

  it('lets go of them five seconds after the last movement, with no tick to say so', () => {
    // A local copy keeps no in-flight table, so nothing speaks for it while it stands still.
    movingTick()
    vi.advanceTimersByTime(STANDSTILL_MS)
    expect(freshness.fresh).toBe(false)
    expect(onChange.mock.calls).toEqual([[false]])
  })

  it('counts an item landing as movement, even with no byte moved', () => {
    freshness.tick({ bytesDone: 0, filesDone: 1, stillForSeconds: 0 })
    vi.advanceTimersByTime(3000)
    freshness.tick({ bytesDone: 0, filesDone: 2, stillForSeconds: 0 })
    vi.advanceTimersByTime(3000)
    expect(freshness.fresh).toBe(true)
  })

  it('takes the backend’s word for a standstill that began before this window looked', () => {
    stillTick(3)
    expect(freshness.fresh).toBe(true)
    vi.advanceTimersByTime(2000)
    expect(freshness.fresh).toBe(false)

    const late = createSpeedFreshness(() => {})
    late.tick({ bytesDone: 50, filesDone: 1, stillForSeconds: 12 })
    expect(late.fresh).toBe(false)
    late.stop()
  })

  it('trusts them again only once progress has kept up long enough to be measured', () => {
    movingTick()
    vi.advanceTimersByTime(30_000)
    movingTick()
    expect(freshness.fresh).toBe(false)
    moveFor(FRESH_AFTER_MS - 200)
    expect(freshness.fresh).toBe(false)
    moveFor(200)
    expect(freshness.fresh).toBe(true)
    expect(onChange.mock.calls).toEqual([[false], [true]])
  })

  it('starts measuring over when progress stops again before that', () => {
    movingTick()
    vi.advanceTimersByTime(30_000)
    movingTick()
    vi.advanceTimersByTime(STANDSTILL_MS)
    movingTick()
    expect(freshness.fresh).toBe(false)
    moveFor(FRESH_AFTER_MS)
    expect(freshness.fresh).toBe(true)
  })

  it('leaves a held operation alone, however long it’s held, and asks for fresh numbers after', () => {
    movingTick()
    freshness.setHeld(true)
    vi.advanceTimersByTime(60_000)
    stillTick()
    expect(freshness.fresh).toBe(true)

    freshness.setHeld(false)
    expect(freshness.fresh).toBe(false)
    vi.advanceTimersByTime(200)
    stillTick()
    expect(freshness.fresh).toBe(false)
    movingTick()
    moveFor(FRESH_AFTER_MS)
    expect(freshness.fresh).toBe(true)
  })

  it('starts over with a new phase, whose numbers are measured from scratch', () => {
    movingTick()
    vi.advanceTimersByTime(STANDSTILL_MS)
    freshness.restart()
    expect(freshness.fresh).toBe(true)
    stillTick()
    vi.advanceTimersByTime(STANDSTILL_MS)
    expect(freshness.fresh).toBe(false)
  })

  it('goes quiet for good once stopped', () => {
    movingTick()
    freshness.stop()
    expect(vi.getTimerCount()).toBe(0)
    vi.advanceTimersByTime(STANDSTILL_MS)
    movingTick()
    freshness.setHeld(true)
    freshness.setHeld(false)
    expect(freshness.fresh).toBe(true)
    expect(vi.getTimerCount()).toBe(0)
  })
})
