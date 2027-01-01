import type { SourceResult } from '../types.js'
import type { Rollup } from '../../rollup.js'
import { fetchRollup, type RollupEnv } from './rollup-endpoint.js'

/** Mirrors `ActiveInstallsDay` in `apps/api-server/src/admin/active-installs.ts`. */
export interface ActiveInstallsDay {
  /** UTC `YYYY-MM-DD`. */
  date: string
  /** Distinct installs that beat this day. */
  dau: number
  /** Installs whose first-ever beat fell on this day. */
  newInstalls: number
  /** The app's runtime this day, summed over installs, in hours. */
  appHours: number
  /** Distinct installs with any beat in [day − 6, day]. */
  wau: number
  /** Distinct installs with any beat in [day − 27, day]. */
  mau: number
  /** Installs by the highest version they ran this day; sums to `dau`. */
  byVersion: Record<string, number>
  /** Installs by OS (`macos`, `windows`, `linux`); sums to `dau`. Absent from a Worker older than the field. */
  byOs?: Record<string, number>
}

/** Mirrors `VersionWindow` in `apps/api-server/src/admin/active-installs.ts`. */
export interface VersionWindow {
  days: 7 | 30 | 90
  /** First day, inclusive. */
  since: string
  /** Last day (the last one counted), inclusive: complete days only. */
  until: string
  /** Distinct installs with any beat in the window. */
  installs: number
  /**
   * Distinct installs with any beat on each version in the window ("installs exposed to v"). An install that
   * upgraded counts under both, so the values can sum past `installs`.
   */
  byVersion: Record<string, number>
}

/** Mirrors `ActiveInstallsResponse`, as the nightly rollup stores it: 180 complete days, oldest first, plus the windows. */
export interface ActiveInstallsData {
  days: ActiveInstallsDay[]
  windows: VersionWindow[]
  /** Which day the numbers end on, and whether they're behind. */
  rollup: Rollup
}

/**
 * The heartbeat population per day and per version window, from the nightly rollup. `data: null` means no run
 * has finished yet, or the Worker predates the rollup: the page reads that as "Not available yet".
 */
export async function fetchActiveInstallsData(env: RollupEnv): Promise<SourceResult<ActiveInstallsData | null>> {
  try {
    const answer = await fetchRollup<Omit<ActiveInstallsData, 'rollup'>>(env, 'active-installs')
    return { ok: true, data: answer && { ...answer.data, rollup: answer.rollup } }
  } catch (e) {
    return { ok: false, error: `Active installs: ${e instanceof Error ? e.message : String(e)}` }
  }
}
