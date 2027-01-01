/**
 * Client-safe freshness of the nightly usage rollup (`apps/api-server/src/admin/usage-rollup.ts`): which day
 * its numbers end on, when they were counted, and whether newer ones should exist by now. Every section
 * that prints rollup numbers prints this too, so old numbers never pass for current ones.
 */
import { formatUtcDateTime } from './format.js'
import { shiftDay } from './time-range.js'

/** Mirrors `RollupResponse` in the api-server, without its data. */
export interface Rollup {
  /** The last complete UTC day the numbers cover, `YYYY-MM-DD`. */
  through: string
  /** When the run that counted them started, RFC 3339 UTC. */
  computedAt: string
  /** The Worker's call: last night's numbers are due and these aren't them. */
  stale: boolean
}

/**
 * The day after the last one counted: what the heartbeat's stats and charts take as their `today`, so "the
 * last N complete days" ends where the numbers do. ❌ Never pass them the real today: until the night's run
 * (and whenever one fails) yesterday has no row, and every tile would read a dash.
 */
export function rollupToday(rollup: Rollup): string {
  return shiftDay(rollup.through, 1)
}

export function freshnessText(rollup: Rollup): string {
  return `Through ${rollup.through} (UTC), counted ${formatUtcDateTime(rollup.computedAt)} UTC`
}

/** The warning on stale numbers, or null when they're current. */
export function staleText(rollup: Rollup): string | null {
  if (!rollup.stale) return null
  return `These numbers are behind: they stop at ${rollup.through} because the nightly count hasn't finished since.`
}
