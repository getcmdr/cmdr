/**
 * Whether an operation's speed, and the time left worked out from it, still describe it.
 *
 * The one rule behind both surfaces that fade those numbers (the progress dialog and a queue row):
 * they go once no byte and no item has moved for {@link STANDSTILL_MS}, and come back once progress
 * has kept up for {@link FRESH_AFTER_MS}, so nothing measured across the wait is ever shown.
 *
 * It keeps its own clock because an operation without an in-flight table (a local copy, a delete)
 * sends nothing while it stands still. That's safe here and ❌ not for the stall notice
 * (`../transfer/transfer-stall.ts`): this only takes a number away, and accuses nobody. Where the
 * backend does say how long it has been still, that counts too, so a view opened mid-wait agrees.
 */

/** How long nothing may move before the numbers go. A slow device that rests for less keeps them. */
export const STANDSTILL_MS = 5_000

/**
 * How long progress has to keep up before the numbers come back. The backend averages its rates over
 * about 3 s (`EWMA_TAU_SECS` in `crates/cmdr-operations/src/eta.rs`), so right after a wait they
 * mostly measure the wait: that's the "29h 19m left" on a copy with seconds to go.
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

  /** Lets go of the numbers when it's time, else looks again when it could be. One timer at most,
   *  and ❌ not one per tick: it asks how long ago the last movement was when it fires. */
  function watch(): void {
    if (stopped || held || !fresh) return
    const left = movedAt + STANDSTILL_MS - Date.now()
    if (left <= 0) {
      letGo()
      return
    }
    timer ??= setTimeout(() => {
      timer = null
      watch()
    }, left)
  }

  /** Progress after a wait: the numbers come back once it has kept up. */
  function measure(now: number, stoodStill: boolean): void {
    if (measuringSince === null || stoodStill) measuringSince = now
    if (now - measuringSince >= FRESH_AFTER_MS) setFresh(true)
  }

  return {
    get fresh(): boolean {
      return fresh
    },
    tick({ bytesDone, filesDone, stillForSeconds }: MovementTick): void {
      if (stopped) return
      const now = Date.now()
      const first = counters === null
      const moved = counters !== null && (bytesDone !== counters.bytesDone || filesDone !== counters.filesDone)
      const stoodStill = now - movedAt >= STANDSTILL_MS
      counters = { bytesDone, filesDone }
      if (first || moved) movedAt = now
      movedAt = Math.min(movedAt, now - stillForSeconds * 1000)
      if (held) return
      // The timer may be late (a hidden window), so a tick that ends a wait checks for itself.
      if (fresh && moved && stoodStill) letGo()
      if (!fresh && moved) measure(now, stoodStill)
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
      measuringSince = null
      setFresh(true)
    },
    stop(): void {
      stopped = true
      clearTimer()
    },
  }
}
