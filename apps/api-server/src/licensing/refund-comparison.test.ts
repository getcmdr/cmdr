import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import worker from '../index'
import { createBaseEnv } from '../cron-test-helpers'
import { createSqliteD1, type SqliteD1 } from '../sqlite-d1-test-helper'
import type { Bindings } from '../types'
import {
  checkRefundComparisonFreshness,
  compareRefundsWithPaddle,
  maxAlertsPerRun,
  maxRequestsPerRun,
} from './refund-comparison'

/** The daily comparison against a real SQLite, with a Paddle that pages and filters like the real one. */

vi.mock('../email/send', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../email/send')>()),
  sendEmail: vi.fn(() => Promise.resolve()),
  checkEmailPath: vi.fn(() => Promise.resolve()),
}))

const day1 = new Date('2027-01-10T00:00:00.000Z')
const hours = (from: Date, count: number) => new Date(from.getTime() + count * 60 * 60 * 1000)
const long = '2026-12-20T00:00:00.000000Z'

interface PaddleAdjustmentStub {
  id: string
  transaction_id: string
  action: string
  type: string
  status: string
  updated_at: string
}

let db: SqliteD1
let adjustments: PaddleAdjustmentStub[]
let transactions: Array<{ id: string; status: string; subscription_id: string | null }>
let requests: URL[]
/** Answers instead of the stub when it returns something. */
let intercept: (url: URL) => Response | undefined
let logged: string[]

function paddle(input: RequestInfo | URL): Promise<Response> {
  const url = new URL(input instanceof Request ? input.url : input)
  if (url.host !== 'api.paddle.com') return Promise.resolve(new Response('OK'))
  requests.push(url)
  const intercepted = intercept(url)
  if (intercepted) return Promise.resolve(intercepted)

  const perPage = Number(url.searchParams.get('per_page'))
  const after = url.searchParams.get('after') ?? ''
  const ids = url.searchParams.get('id')?.split(',')
  const all = (url.pathname === '/adjustments' ? adjustments : transactions)
    .filter(({ id }) => id > after && (ids === undefined || ids.includes(id)))
    .sort((a, b) => (a.id < b.id ? -1 : 1))
  return Promise.resolve(
    Response.json({ data: all.slice(0, perPage), meta: { pagination: { has_more: all.length > perPage } } }),
  )
}

const env = (overrides: Record<string, unknown> = {}) =>
  createBaseEnv({
    TELEMETRY_DB: db.d1,
    PADDLE_ENVIRONMENT: 'live',
    PADDLE_API_KEY_LIVE: 'test-paddle-key',
    ...overrides,
  }) as unknown as Bindings

const number = (n: number) => String(n).padStart(4, '0')

interface PurchaseStub {
  /** Null on a row whose keys were never minted. */
  type: string | null
  revoked: boolean
  status: string
  subscription: string | null
  inPaddle: boolean
}

/** A purchase both sides agree on, unless told otherwise. */
function purchase(n: number, overrides: Partial<PurchaseStub> = {}): string {
  const { type, revoked, status, subscription, inPaddle } = {
    type: 'commercial_perpetual',
    revoked: false,
    status: 'completed',
    subscription: null,
    inPaddle: true,
    ...overrides,
  }
  const id = `txn_test_${number(n)}`
  db.sqlite
    .prepare(
      `INSERT INTO license_issuance (transaction_id, license_type, claimed_at, revoked_at) VALUES (?, ?, '2026-12-01', ?)`,
    )
    .run(id, type, revoked ? '2026-12-21' : null)
  if (inPaddle) transactions.push({ id, status, subscription_id: subscription })
  return id
}

/** An adjustment in Paddle, and in our ledger at `recordedAs` (null: its webhook never came). */
function adjustment(
  n: number,
  transactionId: string,
  overrides: Partial<PaddleAdjustmentStub> = {},
  recordedAs: string | null = null,
  recordedAt = long,
): void {
  const entry = {
    id: `adj_test_${number(n)}`,
    transaction_id: transactionId,
    action: 'refund',
    type: 'full',
    status: 'approved',
    updated_at: long,
    ...overrides,
  }
  adjustments.push(entry)
  if (recordedAs === null) return
  db.sqlite
    .prepare(
      `INSERT INTO license_adjustments
         (adjustment_id, transaction_id, action, scope, status, paddle_updated_at, received_at)
       VALUES (?, ?, ?, ?, ?, ?, '2026-12-20')`,
    )
    .run(entry.id, transactionId, entry.action, entry.type, recordedAs, recordedAt)
}

const alerts = () =>
  (
    db.sqlite.prepare(`SELECT message FROM ops_events WHERE kind = 'license-mismatch' ORDER BY id`).all() as Array<{
      message: string
    }>
  ).map(({ message }) => message)

const ledger = () => [
  db.sqlite.prepare(`SELECT * FROM license_issuance ORDER BY transaction_id`).all(),
  db.sqlite.prepare(`SELECT * FROM license_adjustments ORDER BY adjustment_id`).all(),
]

beforeEach(() => {
  db = createSqliteD1()
  adjustments = []
  transactions = []
  requests = []
  logged = []
  intercept = () => undefined
  vi.useFakeTimers({ toFake: ['Date'], now: day1 })
  vi.stubGlobal('fetch', vi.fn(paddle))
  for (const level of ['log', 'warn', 'error'] as const) {
    vi.spyOn(console, level).mockImplementation((...parts: unknown[]) => void logged.push(parts.map(String).join(' ')))
  }
})

afterEach(() => {
  vi.useRealTimers()
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

describe('what the comparison calls a mismatch', () => {
  it('stays quiet when both sides agree', async () => {
    purchase(1)
    purchase(2, { type: 'commercial_subscription', subscription: 'sub_1' })
    adjustment(1, purchase(3, { revoked: true }), {}, 'approved')
    adjustment(2, purchase(4), { type: 'partial' }, 'approved')
    adjustment(3, 'txn_test_renewal', { action: 'credit', type: 'partial' }, 'approved')

    await compareRefundsWithPaddle(env(), day1)

    expect(alerts()).toEqual([])
    expect(logged.join('\n')).toContain('finished. Mismatches: none')
  })

  it.each([
    ['a full refund', { action: 'refund', type: 'full' }],
    ['a chargeback', { action: 'chargeback', type: 'partial' }],
  ])('%s whose webhook never came, on a license that still works', async (_, overrides) => {
    const id = purchase(1)
    adjustment(1, id, overrides)

    await compareRefundsWithPaddle(env(), day1)

    expect(alerts()).toEqual([expect.stringContaining(`for ${id}, but its license still works`)])
  })

  it('a refund we recorded and then never revoked on', async () => {
    adjustment(1, purchase(1), {}, 'approved')

    await compareRefundsWithPaddle(env(), day1)

    expect(alerts()).toEqual([expect.stringContaining('its license still works')])
  })

  it.each([
    ['partial refund', { type: 'partial' }],
    ['refund that waits for approval', { status: 'pending_approval' }],
    ['credit', { action: 'credit', type: 'partial' }],
  ])('a %s we never heard of: the license is fine, the webhook isn’t', async (_, overrides) => {
    adjustment(1, purchase(1), overrides)

    await compareRefundsWithPaddle(env(), day1)

    expect(alerts()).toEqual([expect.stringContaining('Our ledger never heard of')])
  })

  it('an adjustment on a transaction we have no purchase for, such as a renewal', async () => {
    adjustment(1, 'txn_test_renewal')

    await compareRefundsWithPaddle(env(), day1)

    expect(alerts()).toEqual([expect.stringContaining('Our ledger never heard of')])
  })

  it('a status Paddle has moved on from', async () => {
    adjustment(1, purchase(1), { status: 'rejected' }, 'pending_approval', '2026-12-19T00:00:00Z')

    await compareRefundsWithPaddle(env(), day1)

    expect(alerts()).toEqual([expect.stringContaining('is rejected, but our ledger still has it as pending_approval')])
  })

  it('not a status our side is ahead on: the webhook landed while we asked', async () => {
    const id = purchase(1, { revoked: true })
    adjustment(1, id, { status: 'pending_approval' }, 'approved', '2026-12-21T00:00:00Z')

    await compareRefundsWithPaddle(env(), day1)

    expect(alerts()).toEqual([])
  })

  it('not a change from the last hour, whose webhook may be on its way, until the next pass', async () => {
    adjustment(1, purchase(1), { updated_at: hours(day1, -0.5).toISOString() })

    await compareRefundsWithPaddle(env(), day1)
    expect(alerts()).toEqual([])

    await compareRefundsWithPaddle(env(), hours(day1, 24))
    expect(alerts()).toHaveLength(1)
  })

  it('a purchase Paddle canceled or doesn’t know', async () => {
    const canceled = purchase(1, { status: 'canceled' })
    const unknown = purchase(2, { inPaddle: false })

    await compareRefundsWithPaddle(env(), day1)

    expect(alerts()).toEqual([
      expect.stringContaining(`for ${canceled}, but Paddle says that purchase is canceled`),
      expect.stringContaining(`for ${unknown}, a purchase Paddle doesn't know`),
    ])
  })

  it('a one-time license that is a subscription in Paddle, which a cancellation couldn’t end', async () => {
    const id = purchase(1, { subscription: 'sub_1' })

    await compareRefundsWithPaddle(env(), day1)

    expect(alerts()).toEqual([expect.stringContaining(`${id} as a one-time license, but it's a subscription`)])
  })

  it('not a purchase that was never fulfilled', async () => {
    purchase(1, { type: null, inPaddle: false })

    await compareRefundsWithPaddle(env(), day1)

    expect(alerts()).toEqual([])
  })

  it('a revocation with no refund behind it, once: no fix makes it go away', async () => {
    const id = purchase(1, { revoked: true })

    await compareRefundsWithPaddle(env(), day1)
    vi.setSystemTime(hours(day1, 24 * 30))
    await compareRefundsWithPaddle(env(), hours(day1, 24 * 30))

    expect(alerts()).toEqual([expect.stringContaining(`The license for ${id} is revoked in our ledger`)])
  })

  it('a revocation with only a refund that doesn’t call for one', async () => {
    adjustment(1, purchase(1, { revoked: true }), { status: 'rejected' }, 'rejected')
    adjustment(2, purchase(2, { revoked: true }), { type: 'partial' }, 'approved')

    await compareRefundsWithPaddle(env(), day1)

    expect(alerts()).toHaveLength(2)
  })

  it('not a license we handed out: Paddle never knew it', async () => {
    db.sqlite.exec(
      `INSERT INTO license_issuance (transaction_id, license_type, claimed_at, source)
       VALUES ('manual-TEST', 'commercial_perpetual', '2026-12-01', 'manual')`,
    )

    await compareRefundsWithPaddle(env(), day1)

    expect(alerts()).toEqual([])
  })

  it('not a chargeback Paddle won back: that license stays revoked on purpose', async () => {
    adjustment(1, purchase(1, { revoked: true }), { action: 'chargeback', status: 'reversed' }, 'reversed')

    await compareRefundsWithPaddle(env(), day1)

    expect(alerts()).toEqual([])
  })
})

describe('what it may touch', () => {
  it('never changes a license or an adjustment, whatever it finds', async () => {
    adjustment(1, purchase(1))
    adjustment(2, purchase(2), { status: 'rejected' }, 'pending_approval')
    purchase(3, { revoked: true })
    purchase(4, { status: 'canceled' })
    const before = ledger()

    await compareRefundsWithPaddle(env(), day1)

    expect(alerts()).toHaveLength(4)
    expect(ledger()).toEqual(before)
  })

  it('only reads from Paddle', async () => {
    adjustment(1, purchase(1))

    await compareRefundsWithPaddle(env(), day1)

    const methods = vi.mocked(fetch).mock.calls.map(([, init]) => init?.method ?? 'GET')
    expect(new Set(methods)).toEqual(new Set(['GET']))
  })

  it('logs counts and kinds, never an id', async () => {
    adjustment(1, purchase(1))

    await compareRefundsWithPaddle(env(), day1)

    expect(logged.join('\n')).toContain('refunded-but-active: 1')
    expect(logged.join('\n')).not.toMatch(/txn_|adj_/)
  })
})

describe('a pass over more than one page', () => {
  it('reads every adjustment and every purchase, across page borders', async () => {
    for (let n = 1; n <= 101; n++) adjustment(n, `txn_renewal_${number(n)}`, { type: 'partial' }, 'approved')
    for (let n = 1; n <= 61; n++) purchase(n)
    for (const n of [50, 51, 101]) adjustments[n - 1].status = 'rejected'
    for (const n of [30, 31, 60, 61]) transactions[n - 1].status = 'canceled'

    await compareRefundsWithPaddle(env(), day1)

    expect(alerts()).toHaveLength(7)
    expect(requests.filter(({ pathname }) => pathname === '/adjustments')).toHaveLength(3)
    expect(requests.filter(({ pathname }) => pathname === '/transactions')).toHaveLength(3)
  })

  it('stops at its limit, goes on where it stopped, and only then counts as finished', async () => {
    const pages = maxRequestsPerRun + 2
    for (let n = 1; n <= pages * 50; n++) adjustment(n, `txn_renewal_${number(n)}`, { type: 'partial' }, 'approved')
    adjustments[0].status = 'rejected'
    adjustments[pages * 50 - 1].status = 'rejected'

    await compareRefundsWithPaddle(env(), day1)
    expect(requests).toHaveLength(maxRequestsPerRun)
    expect(alerts()).toHaveLength(1)
    await expect(checkRefundComparisonFreshness(env(), day1)).rejects.toThrow('never')

    await compareRefundsWithPaddle(env(), hours(day1, 3))
    expect(requests).toHaveLength(pages)
    expect(alerts()).toHaveLength(2)
    await expect(checkRefundComparisonFreshness(env(), hours(day1, 3))).resolves.toBeUndefined()
  })

  it('goes on in the middle of the purchases too', async () => {
    const batches = maxRequestsPerRun + 1
    for (let n = 1; n <= batches * 30; n++) purchase(n)
    for (const n of [1, batches * 30]) transactions[n - 1].status = 'canceled'

    await compareRefundsWithPaddle(env(), day1)
    expect(alerts()).toHaveLength(1)
    await compareRefundsWithPaddle(env(), hours(day1, 3))

    expect(alerts()).toHaveLength(2)
    expect(logged.at(-1)).toContain('finished')
  })

  it('sees an old refund whose status changed long after: each pass starts from the first one', async () => {
    const id = purchase(1)
    adjustment(1, id, { action: 'chargeback_warning' }, 'approved')
    await compareRefundsWithPaddle(env(), day1)
    expect(alerts()).toEqual([])

    adjustments[0] = { ...adjustments[0], action: 'chargeback', updated_at: '2027-05-01T00:00:00Z' }
    const later = new Date('2027-05-02T00:00:00Z')
    await compareRefundsWithPaddle(env(), later)

    expect(alerts()).toHaveLength(1)
  })
})

describe('alerts', () => {
  it('reminds of an unfixed mismatch after a week, and not before', async () => {
    adjustment(1, purchase(1))

    for (const [day, expected] of [
      [0, 1],
      [1, 1],
      [6, 1],
      [8, 2],
    ]) {
      const now = hours(day1, 24 * day)
      db.sqlite.exec(`UPDATE ops_events SET created_at = '2027-01-10 00:00:05'`)
      await compareRefundsWithPaddle(env(), now)
      expect(alerts(), `day ${String(day)}`).toHaveLength(expected)
    }
  })

  it('alerts only once about a missed adjustment that leaves no license wrong', async () => {
    adjustment(1, purchase(1), { type: 'partial' })

    await compareRefundsWithPaddle(env(), day1)
    db.sqlite.exec(`UPDATE ops_events SET created_at = '2027-01-10 00:00:05'`)
    await compareRefundsWithPaddle(env(), hours(day1, 24 * 30))

    expect(alerts()).toHaveLength(1)
  })

  it('tells two alike refunds on one purchase apart', async () => {
    const id = purchase(1)
    adjustment(1, id, { type: 'partial' })
    adjustment(2, id, { type: 'partial' })

    await compareRefundsWithPaddle(env(), day1)

    expect(new Set(alerts()).size).toBe(2)
  })

  it('a refunded license that still works never waits behind the limit', async () => {
    for (let n = 1; n <= maxAlertsPerRun; n++) adjustment(n, purchase(n), { type: 'partial' })
    adjustment(maxAlertsPerRun + 1, purchase(maxAlertsPerRun + 1))

    await compareRefundsWithPaddle(env(), day1)

    expect(alerts().at(-1)).toContain('its license still works')
  })

  it('sends a bounded number a run, says how many wait, and sends them with the next pass', async () => {
    for (let n = 1; n <= maxAlertsPerRun + 5; n++) adjustment(n, purchase(n), { type: 'partial' })

    await compareRefundsWithPaddle(env(), day1)
    expect(alerts()).toHaveLength(maxAlertsPerRun + 1)
    expect(alerts().at(-1)).toContain('5 more mismatches')

    // SQLite stamps the real time, and this test lives in its own.
    db.sqlite.exec(`UPDATE ops_events SET created_at = '2027-01-10 00:00:05'`)
    await compareRefundsWithPaddle(env(), hours(day1, 24))
    expect(new Set(alerts()).size).toBe(maxAlertsPerRun + 5 + 1)
  })

  it('an alert that can’t be stored stops the run, and the next one sends it', async () => {
    adjustment(1, purchase(1))
    db.sqlite.exec(`ALTER TABLE ops_events RENAME TO ops_events_away`)

    await expect(compareRefundsWithPaddle(env(), day1)).rejects.toThrow('ops_events')
    db.sqlite.exec(`ALTER TABLE ops_events_away RENAME TO ops_events`)
    await compareRefundsWithPaddle(env(), hours(day1, 3))

    expect(alerts()).toHaveLength(1)
  })
})

describe('a run that goes wrong', () => {
  it('throws, and the next run goes on from the page it failed on', async () => {
    for (let n = 1; n <= 60; n++) adjustment(n, `txn_renewal_${number(n)}`, { type: 'partial' }, 'approved')
    intercept = (url) => (url.searchParams.has('after') ? new Response('oops', { status: 500 }) : undefined)

    await expect(compareRefundsWithPaddle(env(), day1)).rejects.toThrow('HTTP 500 for the adjustments list (not JSON)')
    intercept = () => undefined
    requests = []
    await compareRefundsWithPaddle(env(), hours(day1, 3))

    expect(requests.map((url) => url.searchParams.get('after'))).toEqual(['adj_test_0050'])
    expect(logged.join('\n')).toContain('finished')
  })

  it('names the permission when Paddle refuses the list', async () => {
    intercept = () => Response.json({ error: { code: 'forbidden' } }, { status: 403 })

    await expect(compareRefundsWithPaddle(env(), day1)).rejects.toThrow(/forbidden.*permission/)
  })

  it.each([
    ['HTML', () => new Response('<html></html>')],
    ['no list', () => Response.json({ meta: { pagination: { has_more: false } } })],
    ['no paging', () => Response.json({ data: [] })],
    ['more pages but nothing on this one', () => Response.json({ data: [], meta: { pagination: { has_more: true } } })],
    [
      'an entry that isn’t an adjustment',
      () => Response.json({ data: [{ id: 'adj_test_1' }], meta: { pagination: { has_more: false } } }),
    ],
  ])('never takes %s for "no refunds"', async (_, answer) => {
    intercept = answer

    await expect(compareRefundsWithPaddle(env(), day1)).rejects.toThrow(/can't read/)
    await expect(checkRefundComparisonFreshness(env(), day1)).rejects.toThrow('never')
  })

  it('never takes a garbled purchase for a paid one', async () => {
    purchase(1)
    intercept = (url) =>
      url.pathname === '/transactions'
        ? Response.json({ data: [{ id: 'txn_test_0001' }], meta: { pagination: { has_more: false } } })
        : undefined

    await expect(compareRefundsWithPaddle(env(), day1)).rejects.toThrow(/can't read/)
  })

  it('throws without an API key, since then nobody compares anything', async () => {
    await expect(compareRefundsWithPaddle(env({ PADDLE_API_KEY_LIVE: undefined }), day1)).rejects.toThrow('API key')
  })
})

describe('when it runs', () => {
  it('once a day', async () => {
    await compareRefundsWithPaddle(env(), day1)
    requests = []

    await compareRefundsWithPaddle(env(), hours(day1, 21))
    expect(requests).toHaveLength(0)

    await compareRefundsWithPaddle(env(), hours(day1, 24))
    expect(requests).toHaveLength(1)
  })

  it('only on the live ledger', async () => {
    const sandbox = env({ PADDLE_ENVIRONMENT: 'sandbox' })

    await compareRefundsWithPaddle(sandbox, day1)
    await checkRefundComparisonFreshness(sandbox, day1)

    expect(requests).toHaveLength(0)
  })

  it('the watchdog wants today’s pass by noon, so one missed day is enough', async () => {
    await compareRefundsWithPaddle(env(), day1)

    await expect(checkRefundComparisonFreshness(env(), hours(day1, 12))).resolves.toBeUndefined()
    await expect(checkRefundComparisonFreshness(env(), hours(day1, 36))).rejects.toThrow(day1.toISOString())
  })
})

describe('on the cron', () => {
  const tick = (hour: number) =>
    ({ scheduledTime: hours(day1, hour).getTime(), cron: '0 */3 * * *' }) as ScheduledController
  const events = (kind: string) =>
    db.sqlite.prepare(`SELECT message, notified_at FROM ops_events WHERE kind = ?`).all(kind) as Array<{
      message: string
      notified_at: string | null
    }>

  it('a mismatch is in the digest of the tick that found it', async () => {
    adjustment(1, purchase(1))

    await worker.scheduled(tick(3), env())

    expect(events('license-mismatch')).toEqual([
      {
        message: expect.stringContaining('its license still works') as string,
        notified_at: expect.any(String) as string,
      },
    ])
  })

  it('a failed run alerts at once, with no tick of grace', async () => {
    intercept = () => new Response('oops', { status: 500 })

    await worker.scheduled(tick(3), env())

    expect(events('cron-failure').map(({ message }) => message)).toEqual([expect.stringContaining('Refund comparison')])
  })

  it('the noon tick says so when no pass has finished', async () => {
    db.sqlite.exec(`INSERT INTO refund_comparison (id, last_pass_started_at) VALUES (1, '2027-01-08T00:00:00.000Z')`)
    intercept = () => new Response('oops', { status: 500 })

    await worker.scheduled(tick(12), env())

    expect(events('cron-failure').map(({ message }) => message)).toContainEqual(
      expect.stringContaining('Refund comparison freshness'),
    )
  })
})
