/**
 * What a row key means: the kind it asks for, turned into each row's `PlanAction` (pure). Whether the
 * row takes it is the backend's answer (`sync_set_action`), ❌ never decided here.
 */

import type { PlanAction, SyncRow } from '#lib/tauri-commands/sync.js'

/**
 * What a row key asks for; the state turns it into each row's `PlanAction`. `cycle` is a click on
 * a row's arrow (or C): the lead row's next choice (`SyncRow.choices`), which the selection takes too.
 */
export type RowActionKind = 'copyToRight' | 'copyToLeft' | 'delete' | 'skip' | 'reset' | 'reverse' | 'cycle'

/** A copy the other way; a delete becomes a copy of what it would have deleted. */
const REVERSED: Partial<Record<PlanAction, PlanAction>> = {
  copyToRight: 'copyToLeft',
  copyToLeft: 'copyToRight',
  deleteLeft: 'copyToRight',
  deleteRight: 'copyToLeft',
}

/** What a row key means for one row, or `null` where it means nothing there. */
export function actionFor(kind: Exclude<RowActionKind, 'reset' | 'skip' | 'cycle'>, row: SyncRow): PlanAction | null {
  switch (kind) {
    case 'copyToRight':
    case 'copyToLeft':
      return kind
    case 'delete':
      // The side that has it; on both sides, the right (the side a sync writes by default).
      return row.left !== null && row.right === null ? 'deleteLeft' : 'deleteRight'
    case 'reverse':
      return REVERSED[row.action] ?? null
  }
}

/** How one row key goes out: its kind for every target row, and what the lead row settled. */
export interface LeadPlan {
  kind: RowActionKind
  /** Space on a skipped row (or a cycle back to the plan) puts the targets back to the plan. */
  skipToReset: boolean
  /** A cycle's action: the lead row's next choice. */
  cycleTo: PlanAction | null
}

/**
 * What a row key means given its lead row (the clicked or cursor row), or `null` when it means
 * nothing there. Space on a skipped row resets; a cycle takes the lead's next choice, and its
 * plan's own action is a reset.
 */
export function leadPlanOf(kind: RowActionKind, lead: SyncRow | undefined): LeadPlan | null {
  if (kind !== 'cycle') {
    return { kind, skipToReset: kind === 'skip' && lead?.action === 'skip' && lead.userChanged, cycleTo: null }
  }
  const next = lead?.choices[1]
  if (lead === undefined || next === undefined) return null
  if (next === lead.defaultAction) return { kind: 'reset', skipToReset: true, cycleTo: null }
  return { kind, skipToReset: false, cycleTo: next }
}
