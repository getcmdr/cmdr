import type { DashboardSelection, SourceResult } from '../types.js'
import type { FeatureUsageData, FeatureUsagePeriods } from '../../feature-usage.js'
import { fetchRollup, type RollupEnv } from './rollup-endpoint.js'

/**
 * The Product page's feature usage, from the nightly rollup: the range's complete days through the last day
 * counted, and the same length before it for the change column. `data: null` means no run has finished yet.
 */
export async function fetchFeatureUsagePeriods(
  env: RollupEnv,
  selection: DashboardSelection,
): Promise<SourceResult<FeatureUsagePeriods | null>> {
  try {
    const answer = await fetchRollup<{ current: FeatureUsageData; previous: FeatureUsageData }>(
      env,
      `feature-usage-${selection.range}`,
    )
    return { ok: true, data: answer && { ...answer.data, rollup: answer.rollup } }
  } catch (e) {
    return { ok: false, error: `Feature usage: ${e instanceof Error ? e.message : String(e)}` }
  }
}
