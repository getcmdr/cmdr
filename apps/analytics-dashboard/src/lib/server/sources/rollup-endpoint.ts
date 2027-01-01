import type { Rollup } from '../../rollup.js'
import { fetchWorkerEndpoint, WorkerHttpError } from './worker-endpoint.js'

export interface RollupEnv {
  LICENSE_SERVER_ADMIN_TOKEN: string
  /** Optional override for the api-server base URL (local QA). Defaults to production. */
  WORKER_BASE_URL?: string
}

/**
 * One nightly answer from `/admin/usage-rollup/:name`, or null on a 404: no run has finished yet, or the
 * Worker predates the endpoint (the two deploy in parallel). Uncached on purpose: the Worker reads one row,
 * and a cached answer would hide a new night's numbers, or a stale flag, for the cache's lifetime.
 */
export async function fetchRollup<T>(env: RollupEnv, name: string): Promise<{ rollup: Rollup; data: T } | null> {
  try {
    const { data, ...rollup } = await fetchWorkerEndpoint<Rollup & { data: T }>(
      env.LICENSE_SERVER_ADMIN_TOKEN,
      `/admin/usage-rollup/${name}`,
      env.WORKER_BASE_URL,
    )
    return { rollup, data }
  } catch (e) {
    if (e instanceof WorkerHttpError && e.status === 404) return null
    throw e
  }
}
