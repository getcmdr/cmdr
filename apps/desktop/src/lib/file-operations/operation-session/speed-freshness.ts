/**
 * Whether an operation's speed, and the time left worked out from it, still describe it.
 *
 * The one rule behind both surfaces that fade those numbers (the progress dialog and a queue row):
 * they go once no byte and no item has moved for {@link STANDSTILL_MS}, and come back once progress
 * has kept up for {@link FRESH_AFTER_MS}, so nothing measured across the wait is ever shown.
 *
 * A slow link that lands one big chunk every six to ten seconds isn't standing still, it's slow.
 * So a second rest of up to {@link PACE_LIMIT_MS} within {@link PACE_MEMORY_MS} makes that the pace:
 * the numbers come back, and stay through rests like it. The first such rest does fade them once.
 *
 * It keeps its own clock because an operation without an in-flight table (a local copy, a delete)
 * sends nothing while it stands still. That's safe here and ❌ not for the stall notice
 * (`../transfer/transfer-stall.ts`): this only takes a number away, and accuses nobody. Until this
 * window has seen a movement itself, the backend's word for how long it has been still counts, so a
 * view opened mid-wait agrees.
 */

/** How long nothing may move before the numbers go. A slow device that rests for less keeps them. */
export const STANDSTILL_MS = 5_000

/** The longest rest that can still be a slow link's pace. The backend's `PACE_LIMIT`
 *  (`crates/cmdr-operations/src/eta.rs`) draws the same line. */
export const PACE_LIMIT_MS = 15_000

/** How long a long rest is remembered: two within this make a pace, and it lasts this long after. */
export const PACE_MEMORY_MS = 30_000

/**
 * How long progress has to keep up before the numbers come back. The backend starts its rates over
 * after a standstill and has them a second into the progress (`START_OVER_SPAN` in
 * `crates/cmdr-operations/src/eta.rs`); the rest is for them to settle.
 */
export const FRESH_AFTER_MS = 3_000

/** What one progress tick says about movement. */
export interface MovementTick {
  bytesDone: number
  filesDone: number
  /** The backend's `activity.stillForSeconds`, or zero when it reports no activity. */
  stillForSeconds: number
}

export interface SpeedFreshness {
  readonly fresh: boolean
  tick: (tick: MovementTick) => void
  /** Whether a wait with its own rule is on: a pause, an open question, a dropped server. The clock
   *  rests meanwhile, and its end asks for fresh numbers. */
  setHeld: (held: boolean) => void
  /** The backend measures from scratch (a new phase), so the next numbers are fresh. */
  restart: () => void
  /** The operation ended, or nobody watches it: nothing changes from here on. */
  stop: () => void
}

/** `onChange` hears every flip of `fresh`, after it happened. */
export function createSpeedFreshness(onChange: (fresh: boolean) => void): SpeedFreshness {
  let fresh = true
  let held = false
  let stopped = false
  /** The counters of the last tick, or `null` before the first one. */
  let counters: { bytesDone: number; filesDone: number } | null = null
  let movedAt = 0
  /** Whether `movedAt` is a movement this window saw. */
  let sawMovement = false
  /** When the last rest that could be a pace ended. */
  let restedAt = -Infinity
  /** Until when rests like that are this operation's pace. */
  let paceUntil = -Infinity
  /** When the progress being measured started, while the numbers are away. */
  let measuringSince: number | null = null
  let timer: ReturnType<typeof setTimeout> | null = null

  function setFresh(next: boolean): void {
    if (fresh === next) return
    fresh = next
    onChange(next)
  }

  function clearTimer(): void {
    if (timer !== null) clearTimeout(timer)
    timer = null
  }

  function letGo(): void {
    clearTimer()
    measuringSince = null
    setFresh(false)
  }

  function hasMoved(bytesDone: number, filesDone: number): boolean {
    return counters !== null && (bytesDone !== counters.bytesDone || filesDone !== counters.filesDone)
  }

  /** How long nothing may move right now before the numbers go. */
  function patience(): number {
    return movedAt < paceUntil ? PACE_LIMIT_MS : STANDSTILL_MS
  }

  /** A movement ended a long rest: notes whether such rests are the operation's pace. */
  function noteRest(now: number, restMs: number): void {
    if (restMs > PACE_LIMIT_MS) {
      restedAt = paceUntil = -Infinity
      return
    }
    if (now - restedAt <= PACE_MEMORY_MS) paceUntil = now + PACE_MEMORY_MS
    restedAt = now
  }

  /** Lets go of the numbers when it's time, else looks again when it could be. One timer at most,
   *  and ❌ not one per tick: it asks how long ago the last movement was when it fires. */
  function watch(): void {
    if (stopped || held || !fresh) return
    const left = movedAt + patience() - Date.now()
    if (left <= 0) {
      letGo()
      return
    }
    timer ??= setTimeout(
      () => {
        timer = null
        watch()
      },
      Math.min(left, STANDSTILL_MS),
    ) // The patience can run out while it waits.
  }

  /** Progress after a wait: the numbers come back once it has kept up, at whatever pace. */
  function measure(now: number, stoodStill: boolean): void {
    if (measuringSince === null || stoodStill) measuringSince = now
    if (now < paceUntil || now - measuringSince >= FRESH_AFTER_MS) setFresh(true)
  }

  return {
    get fresh(): boolean {
      return fresh
    },
    tick({ bytesDone, filesDone, stillForSeconds }: MovementTick): void {
      if (stopped) return
      const now = Date.now()
      const first = counters === null
      const moved = hasMoved(bytesDone, filesDone)
      const restMs = now - movedAt
      const longRest = moved && restMs >= STANDSTILL_MS
      counters = { bytesDone, filesDone }
      if (first || moved) movedAt = now
      sawMovement ||= moved
      // ❌ Not once movement was seen: right after one, a tick can still carry the stillness from
      // before it (the backend's reading is up to a second old), and would take the numbers away.
      if (!sawMovement) movedAt = Math.min(movedAt, now - stillForSeconds * 1000)
      if (held) return
      if (longRest) noteRest(now, restMs)
      // The timer may be late (a hidden window), so a tick that ends a wait checks for itself.
      if (fresh && longRest && now >= paceUntil) letGo()
      if (!fresh && moved) measure(now, longRest)
      watch()
    },
    setHeld(next: boolean): void {
      if (stopped || held === next) return
      held = next
      if (held) {
        clearTimer()
      } else if (counters !== null) {
        movedAt = Date.now()
        letGo()
      }
    },
    restart(): void {
      if (stopped) return
      clearTimer()
      counters = null
      sawMovement = false
      restedAt = paceUntil = -Infinity
      measuringSince = null
      setFresh(true)
    },
    stop(): void {
      stopped = true
      clearTimer()
    },
  }
}
