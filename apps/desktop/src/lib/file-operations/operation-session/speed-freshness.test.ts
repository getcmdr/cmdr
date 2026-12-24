import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createSpeedFreshness, FRESH_AFTER_MS, STANDSTILL_MS, type SpeedFreshness } from './speed-freshness'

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

describe('createSpeedFreshness', () => {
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
