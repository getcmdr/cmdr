/**
 * The daily comparison of our license ledger with Paddle: what would notice a refund webhook that
 * never arrived. A refunded one-time purchase stays `completed` in Paddle, so the ledger is the only
 * thing that can take its license away, and it only learns of the refund from that webhook.
 *
 * ❗ **Read-only towards licenses.** It tells David about a mismatch and changes nothing: ❌ never
 * revoke, reinstate, or write `license_issuance` / `license_adjustments` from here. It writes its own
 * position (`refund_comparison`) and ops events.
 *
 * Every pass reads ALL of Paddle's adjustments and ALL our purchases, oldest first, so nothing can fall
 * between two passes, and a refund approved or reversed months after it was made is still seen: Paddle
 * can't list adjustments by when they changed. DETAILS.md § Comparing with Paddle.
 */

import { insertOpsEvent } from '../ops-events'
import { type Bindings, getPaddleConfig } from '../types'
import { listPaddlePage, type PaddleConfig } from './paddle-api'
import { adjustmentScope, classifyAdjustment, parseAdjustment, type PaddleAdjustment } from './refunds'

/** Paddle requests in one run. With 50 adjustments or 30 purchases each, far past a day's worth today. */
export const maxRequestsPerRun = 20
const adjustmentsPerPage = 50
/** Paddle's page size for transactions, and how many ids one request names. */
const purchasesPerBatch = 30

/** A change this fresh may still have its webhook on the way. The next pass sees it again. */
const settleMs = 60 * 60 * 1000
/** An unfixed mismatch comes back this often, so one missed email doesn't bury it. */
const remindAfterDays = 7
/**
 * New alerts in one run, `refunded-but-active` left out: that one always goes. The rest wait for the
 * next pass, which finds them again, and an alert says how many there are.
 */
export const maxAlertsPerRun = 20

type Stage = 'adjustments' | 'purchases'
interface Position {
  startedAt: string
  stage: Stage
  afterId: string | null
}
interface StoredState {
  position: Position | null
  lastPassStartedAt: string | null
}

export type MismatchKind =
  /** Paddle gave the money back, and the license still works. */
  | 'refunded-but-active'
  /** Paddle has an adjustment we never recorded. */
  | 'adjustment-missing'
  /** We recorded the adjustment, at a status Paddle has moved on from. */
  | 'adjustment-outdated'
  /** An unrevoked purchase Paddle doesn't know, or says isn't paid. */
  | 'purchase-not-paid'
  /** A one-time license whose purchase is a subscription in Paddle, so it could outlive a cancellation. */
  | 'purchase-is-subscription'
  /** We revoked the license, and no refund or chargeback on record calls for it. */
  | 'revoked-without-refund'

/** Kinds that leave no paid-back license working. They may have no fix, so a weekly reminder would be noise. */
const alertsOnlyOnce: ReadonlySet<MismatchKind> = new Set([
  'adjustment-missing',
  'adjustment-outdated',
  'revoked-without-refund',
])

interface Mismatch {
  kind: MismatchKind
  message: string
}

interface StepResult {
  mismatches: Mismatch[]
  /** The last id this step covered, or null when its stage is finished. */
  afterId: string | null
}

/**
 * The cron job. Runs a pass a day: starts one when none has finished today, or goes on with the one
 * under way. Any failure throws, and the next tick goes on from the last finished step.
 */
export async function compareRefundsWithPaddle(env: Bindings, now: Date): Promise<void> {
  // The ledger that counts is the live one: a sandbox refund is a test.
  if (env.PADDLE_ENVIRONMENT !== 'live') return
  const paddle = getPaddleConfig(env)
  if (!paddle) throw new Error('No Paddle API key configured')
  const db = env.TELEMETRY_DB

  const state = await loadState(db)
  const today = now.toISOString().slice(0, 10)
  if (!state.position && state.lastPassStartedAt !== null && state.lastPassStartedAt.slice(0, 10) >= today) return

  let position: Position = state.position ?? { startedAt: now.toISOString(), stage: 'adjustments', afterId: null }
  const tally: Tally = { found: new Map(), alerts: 0, waiting: 0 }

  for (let request = 0; request < maxRequestsPerRun; request++) {
    const step =
      position.stage === 'adjustments'
        ? await compareAdjustments(db, paddle, position.afterId, now)
        : await comparePurchases(db, paddle, position.afterId)

    await sendAlerts(db, step.mismatches, tally, now)

    // Only after the alerts are stored: a run that dies in between repeats the step, never skips it.
    if (step.afterId !== null) position = { ...position, afterId: step.afterId }
    else if (position.stage === 'adjustments') position = { ...position, stage: 'purchases', afterId: null }
    else {
      await finishPass(db, position.startedAt)
      await reportRun(db, 'finished', tally)
      return
    }
    await savePosition(db, position)
  }
  await reportRun(db, 'goes on at the next tick', tally)
}

/** What one run found and did about it. */
interface Tally {
  found: Map<MismatchKind, number>
  alerts: number
  /** Due, and left for the next pass by `maxAlertsPerRun`. */
  waiting: number
}

/** Store an alert for each mismatch that's due. Throws when one can't be stored, so the step is repeated. */
async function sendAlerts(db: D1Database, mismatches: Mismatch[], tally: Tally, now: Date): Promise<void> {
  for (const mismatch of mismatches) {
    tally.found.set(mismatch.kind, (tally.found.get(mismatch.kind) ?? 0) + 1)
    if (!(await isDue(db, mismatch, now))) continue
    if (tally.alerts >= maxAlertsPerRun && mismatch.kind !== 'refunded-but-active') {
      tally.waiting++
      continue
    }
    await insertOpsEvent(db, 'license-mismatch', mismatch.message)
    tally.alerts++
  }
}

/** Say what waits, and log counts and kinds only. ❌ No ids in the log: the ops event names the transaction. */
async function reportRun(db: D1Database, outcome: string, { found, alerts, waiting }: Tally): Promise<void> {
  if (waiting > 0) {
    await insertOpsEvent(
      db,
      'license-mismatch',
      `${String(waiting)} more mismatches between our ledger and Paddle are waiting. They come with the next daily comparisons.`,
    )
  }
  const kinds = [...found].map(([kind, count]) => `${kind}: ${String(count)}`).join(', ')
  console.log(`Refund comparison ${outcome}. Mismatches: ${kinds || 'none'}. New alerts: ${String(alerts)}.`)
}

/**
 * Throws when today's pass hasn't finished. For the noon tick, when it has had five ticks to. It covers
 * what the job can't report itself: a run Cloudflare stopped halfway, and a pass that can't keep up.
 */
export async function checkRefundComparisonFreshness(env: Bindings, now: Date): Promise<void> {
  if (env.PADDLE_ENVIRONMENT !== 'live') return
  const { lastPassStartedAt } = await loadState(env.TELEMETRY_DB)
  if (lastPassStartedAt !== null && lastPassStartedAt.slice(0, 10) >= now.toISOString().slice(0, 10)) return
  throw new Error(
    `The license ledger hasn't been compared with Paddle's refunds today: the last finished pass started ${lastPassStartedAt ?? 'never'}. ` +
      'See apps/api-server/src/licensing/DETAILS.md § Comparing with Paddle.',
  )
}

interface RecordedAdjustment {
  adjustment_id: string
  status: string
  paddle_updated_at: string
}

interface LedgerRow {
  transaction_id: string
  license_type: string | null
  revoked_at: string | null
}

/** One page of Paddle's adjustments, oldest first, against what the webhook recorded and revoked. */
async function compareAdjustments(
  db: D1Database,
  paddle: PaddleConfig,
  afterId: string | null,
  now: Date,
): Promise<StepResult> {
  const page = await listPaddlePage(paddle, 'adjustments', {
    order_by: 'id[ASC]',
    per_page: String(adjustmentsPerPage),
    ...(afterId === null ? {} : { after: afterId }),
  })
  const adjustments = page.data.map((entry) => {
    const adjustment = parseAdjustment(entry)
    if (!adjustment) throw new Error("Paddle's adjustment list has an entry we can't read")
    return adjustment
  })

  // Read after Paddle answered, so a webhook landing in between makes our side newer, never behind.
  const recorded = new Map(
    (
      await selectIn<RecordedAdjustment>(
        db,
        `SELECT adjustment_id, status, paddle_updated_at FROM license_adjustments WHERE adjustment_id IN`,
        adjustments.map((adjustment) => adjustment.id),
      )
    ).map((row) => [row.adjustment_id, row]),
  )
  const ledger = new Map(
    (
      await selectIn<LedgerRow>(
        db,
        `SELECT transaction_id, license_type, revoked_at FROM license_issuance WHERE source = 'paddle' AND transaction_id IN`,
        adjustments.map((adjustment) => adjustment.transaction_id),
      )
    ).map((row) => [row.transaction_id, row]),
  )

  const mismatches = adjustments
    .filter((adjustment) => !isSettling(adjustment, now))
    .map((adjustment) => {
      const row = ledger.get(adjustment.transaction_id)
      return judgeAdjustment(adjustment, recorded.get(adjustment.id), row !== undefined && row.revoked_at === null)
    })
    .filter((mismatch) => mismatch !== null)
  return { mismatches, afterId: page.hasMore ? (adjustments.at(-1)?.id ?? null) : null }
}

function isSettling(adjustment: PaddleAdjustment, now: Date): boolean {
  return now.getTime() - Date.parse(adjustment.updated_at ?? '') < settleMs
}

function judgeAdjustment(
  adjustment: PaddleAdjustment,
  recorded: RecordedAdjustment | undefined,
  licenseWorks: boolean,
): Mismatch | null {
  const { action, status, transaction_id: transactionId } = adjustment
  // The adjustment's id tells two alike on one purchase apart, and finds it in Paddle's dashboard.
  const what = `${adjustmentScope(adjustment)} ${action.replaceAll('_', ' ')} ${adjustment.id}`
  if (licenseWorks && classifyAdjustment(adjustment) === 'revoke') {
    return {
      kind: 'refunded-but-active',
      message: `Paddle approved the ${what} for ${transactionId}, but its license still works: our ledger never revoked it. ${howToFix}`,
    }
  }
  if (!recorded) {
    return {
      kind: 'adjustment-missing',
      message: `Our ledger never heard of Paddle's ${what} (${status}) for ${transactionId}, so its webhook didn't arrive. ${howToFix}`,
    }
  }
  const paddleIsNewer = !(Date.parse(recorded.paddle_updated_at) > Date.parse(adjustment.updated_at ?? ''))
  if (recorded.status !== status && paddleIsNewer) {
    return {
      kind: 'adjustment-outdated',
      message: `Paddle says the ${what} for ${transactionId} is ${status}, but our ledger still has it as ${recorded.status}, so a webhook didn't arrive. ${howToFix}`,
    }
  }
  return null
}

const howToFix = 'Nothing was changed. What to do: apps/api-server/src/licensing/DETAILS.md § Comparing with Paddle.'

interface PurchaseRow extends LedgerRow {
  /** 1 when a recorded adjustment calls for the revocation. */
  has_refund: number
}

/** One batch of our fulfilled purchases against their transactions in Paddle. */
async function comparePurchases(db: D1Database, paddle: PaddleConfig, afterId: string | null): Promise<StepResult> {
  const { results: rows } = await db
    .prepare(
      // `has_refund` takes a reversed one too: Paddle marks a chargeback it won back `reversed`, and that
      // license stays revoked on purpose (DETAILS § Refunds).
      `SELECT transaction_id, license_type, revoked_at,
              EXISTS (SELECT 1 FROM license_adjustments a
                      WHERE a.transaction_id = l.transaction_id AND a.status IN ('approved', 'reversed')
                        AND (a.action = 'chargeback' OR (a.action = 'refund' AND a.scope = 'full'))) AS has_refund
       FROM license_issuance l
       WHERE source = 'paddle' AND transaction_id > ? ORDER BY transaction_id LIMIT ?`,
    )
    .bind(afterId ?? '', purchasesPerBatch)
    .all<PurchaseRow>()

  const mismatches: Mismatch[] = rows
    .filter((row) => row.revoked_at !== null && row.has_refund === 0)
    .map((row) => ({
      kind: 'revoked-without-refund',
      message: `The license for ${row.transaction_id} is revoked in our ledger, but no refund or chargeback is on record for it. ${howToFix}`,
    }))

  // A row without a type was never fulfilled, so there's no license out there to worry about.
  const working = rows.filter((row) => row.revoked_at === null && row.license_type !== null)
  if (working.length > 0) {
    const page = await listPaddlePage(paddle, 'transactions', {
      id: working.map((row) => row.transaction_id).join(','),
      per_page: String(purchasesPerBatch),
    })
    if (page.hasMore) throw new Error('Paddle answered a batch of purchases with more than we asked for')
    const transactions = new Map(page.data.map((entry) => [entry.id, entry]))
    for (const row of working) {
      const mismatch = judgePurchase(row, transactions.get(row.transaction_id))
      if (mismatch) mismatches.push(mismatch)
    }
  }
  return { mismatches, afterId: rows.length < purchasesPerBatch ? null : (rows.at(-1)?.transaction_id ?? null) }
}

function judgePurchase(row: LedgerRow, transaction: Record<string, unknown> | undefined): Mismatch | null {
  const id = row.transaction_id
  if (!transaction) {
    return {
      kind: 'purchase-not-paid',
      message: `Our ledger has a working license for ${id}, a purchase Paddle doesn't know. ${howToFix}`,
    }
  }
  const { status, subscription_id: subscriptionId } = transaction
  if (typeof status !== 'string' || subscriptionId === undefined) {
    throw new Error("Paddle's transaction list has an entry we can't read")
  }
  if (status !== 'completed' && status !== 'paid') {
    return {
      kind: 'purchase-not-paid',
      message: `Our ledger has a working license for ${id}, but Paddle says that purchase is ${status.slice(0, 40)}. ${howToFix}`,
    }
  }
  // A canceled subscription is no mismatch in itself: `/validate` asks Paddle, and the ledger never
  // answers for a subscription. Unless the ledger takes it for a one-time purchase.
  if (row.license_type === 'commercial_perpetual' && subscriptionId !== null) {
    return {
      kind: 'purchase-is-subscription',
      message: `Our ledger has ${id} as a one-time license, but it's a subscription in Paddle, so it could outlive a cancellation. ${howToFix}`,
    }
  }
  return null
}

/** Rows whose key is in `ids`. At most a page of ids, well under D1's 100 bound parameters. */
async function selectIn<T>(db: D1Database, sqlUpToIn: string, ids: string[]): Promise<T[]> {
  if (ids.length === 0) return []
  const { results } = await db
    .prepare(`${sqlUpToIn} (${ids.map(() => '?').join(', ')})`)
    .bind(...ids)
    .all<T>()
  return results
}

/**
 * Whether to alert now: not when the same message went out within `remindAfterDays`, or ever, for the
 * kinds in `alertsOnlyOnce`.
 */
async function isDue(db: D1Database, mismatch: Mismatch, now: Date): Promise<boolean> {
  const since = alertsOnlyOnce.has(mismatch.kind)
    ? ''
    : new Date(now.getTime() - remindAfterDays * 86_400_000).toISOString().slice(0, 19).replace('T', ' ')
  const earlier = await db
    .prepare(`SELECT 1 FROM ops_events WHERE kind = 'license-mismatch' AND message = ? AND created_at > ? LIMIT 1`)
    .bind(mismatch.message, since)
    .first()
  return earlier === null
}

async function loadState(db: D1Database): Promise<StoredState> {
  const row = await db
    .prepare(`SELECT pass_started_at, stage, after_id, last_pass_started_at FROM refund_comparison WHERE id = 1`)
    .first<{
      pass_started_at: string | null
      stage: Stage | null
      after_id: string | null
      last_pass_started_at: string | null
    }>()
  return {
    position:
      row?.pass_started_at && row.stage
        ? { startedAt: row.pass_started_at, stage: row.stage, afterId: row.after_id }
        : null,
    lastPassStartedAt: row?.last_pass_started_at ?? null,
  }
}

async function savePosition(db: D1Database, { startedAt, stage, afterId }: Position): Promise<void> {
  await db
    .prepare(
      `INSERT INTO refund_comparison (id, pass_started_at, stage, after_id) VALUES (1, ?, ?, ?)
       ON CONFLICT (id) DO UPDATE SET
         pass_started_at = excluded.pass_started_at, stage = excluded.stage, after_id = excluded.after_id`,
    )
    .bind(startedAt, stage, afterId)
    .run()
}

async function finishPass(db: D1Database, startedAt: string): Promise<void> {
  await db
    .prepare(
      `INSERT INTO refund_comparison (id, last_pass_started_at) VALUES (1, ?)
       ON CONFLICT (id) DO UPDATE SET
         pass_started_at = NULL, stage = NULL, after_id = NULL, last_pass_started_at = excluded.last_pass_started_at`,
    )
    .bind(startedAt)
    .run()
}
