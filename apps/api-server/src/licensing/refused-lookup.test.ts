import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { app } from '../index'
import { createSqliteD1, type SqliteD1 } from '../sqlite-d1-test-helper'
import { recordIssuedCodes, revokePaddleLicense } from './license-issuance'

/**
 * `/validate` when Paddle won't or can't answer, on a real SQLite. A refused lookup (403) answers a
 * one-time purchase from our ledger and nothing else; every other failure keeps its own answer.
 */

const transactionId = 'txn_test_1'
const nonce = '0123456789abcdef0123456789abcdef'
const upstreamError = { status: 502, body: { error: 'upstream_error' } }

let db: SqliteD1
let paddle: (url: string) => Promise<Response>
let logged: string[]

const forbidden = () =>
  Response.json(
    { error: { type: 'request_error', code: 'forbidden', detail: `No access to ${transactionId}.` } },
    { status: 403 },
  )

async function seedPurchase(licenseType: string) {
  await db.d1
    .prepare(`INSERT INTO license_issuance (transaction_id, claimed_at) VALUES (?, ?)`)
    .bind(transactionId, '2026-12-01T00:00:00.000Z')
    .run()
  await recordIssuedCodes(db.d1, {
    transactionId,
    shortCodes: ['CMDR-TEST-TEST-TEST'],
    quantity: 1,
    licenseType,
    customerEmail: 'buyer@example.com',
    organizationName: 'Test Org',
    issuedAt: '2026-12-01T00:00:00.000Z',
  })
}

async function seedAdjustment(action: string, scope: string, status: string) {
  await db.d1
    .prepare(
      `INSERT INTO license_adjustments
         (adjustment_id, transaction_id, action, scope, status, paddle_updated_at, received_at)
       VALUES ('adj_test_1', ?, ?, ?, ?, '2026-12-02T00:00:00Z', '2026-12-02T00:00:00Z')`,
    )
    .bind(transactionId, action, scope, status)
    .run()
}

async function validate(id = transactionId) {
  const response = await app.request(
    '/validate',
    { method: 'POST', body: JSON.stringify({ transactionId: id, nonce }) },
    {
      TELEMETRY_DB: db.d1,
      // ❌ TEST ONLY: the app's second dev key, public on purpose (`license.test.ts`).
      ED25519_PRIVATE_KEY: Array.from(new TextEncoder().encode('cmdr-TEST-ONLY-dev-license-key-2'), (byte) =>
        byte.toString(16).padStart(2, '0'),
      ).join(''),
      PADDLE_API_KEY_SANDBOX: 'test-paddle-key',
      PADDLE_ENVIRONMENT: 'sandbox',
    },
  )
  return { status: response.status, body: await response.json<Record<string, unknown>>() }
}

beforeEach(() => {
  db = createSqliteD1()
  logged = []
  paddle = () => Promise.resolve(forbidden())
  vi.stubGlobal(
    'fetch',
    vi.fn((input: RequestInfo | URL) => paddle(input instanceof Request ? input.url : input.toString())),
  )
  for (const level of ['log', 'warn', 'error'] as const) {
    vi.spyOn(console, level).mockImplementation((...parts: unknown[]) => void logged.push(parts.join(' ')))
  }
})

afterEach(() => {
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

describe('a lookup Paddle refuses (403)', () => {
  it('answers a one-time purchase active from the ledger, signed, with its end of updates', async () => {
    await seedPurchase('commercial_perpetual')
    const answer = {
      status: 'active',
      type: 'commercial_perpetual',
      organizationName: 'Test Org',
      expiresAt: null,
      updatesUntil: '2027-12-01',
    }

    const { status, body } = await validate()

    expect(status).toBe(200)
    expect(body).toMatchObject(answer)
    const { payload } = body.signedAnswer as { payload: string }
    expect(JSON.parse(atob(payload))).toMatchObject({ ...answer, transactionId, nonce })
  })

  it('answers every seat of the purchase', async () => {
    await seedPurchase('commercial_perpetual')

    expect(await validate(`${transactionId}-2`)).toMatchObject({ status: 200, body: { status: 'active' } })
  })

  it('leaves a subscription unanswered: only Paddle knows whether it still runs', async () => {
    await seedPurchase('commercial_subscription')

    expect(await validate()).toEqual(upstreamError)
  })

  it('leaves a purchase the ledger doesn’t know unanswered', async () => {
    expect(await validate()).toEqual(upstreamError)
  })

  it('leaves a purchase claimed but never fulfilled unanswered', async () => {
    await db.d1
      .prepare(`INSERT INTO license_issuance (transaction_id, claimed_at) VALUES (?, '2026-12-01T00:00:00.000Z')`)
      .bind(transactionId)
      .run()

    expect(await validate()).toEqual(upstreamError)
  })

  it('answers a revoked purchase invalid, without asking Paddle', async () => {
    await seedPurchase('commercial_perpetual')
    await revokePaddleLicense(db.d1, transactionId, new Date())

    expect(await validate()).toMatchObject({ status: 200, body: { status: 'invalid' } })
    expect(fetch).not.toHaveBeenCalled()
  })

  it.each([
    ['a full refund', 'refund', 'full'],
    ['a chargeback', 'chargeback', 'partial'],
  ])('never grants a purchase with %s on record, even before it’s revoked', async (_, action, scope) => {
    await seedPurchase('commercial_perpetual')
    await seedAdjustment(action, scope, 'approved')

    expect(await validate()).toEqual(upstreamError)
  })

  it('still grants after a partial refund, which keeps the license', async () => {
    await seedPurchase('commercial_perpetual')
    await seedAdjustment('refund', 'partial', 'approved')

    expect(await validate()).toMatchObject({ status: 200, body: { status: 'active' } })
  })

  it('leaves it unanswered when the refunds can’t be read', async () => {
    await seedPurchase('commercial_perpetual')
    await db.d1.prepare(`DROP TABLE license_adjustments`).run()

    expect(await validate()).toEqual(upstreamError)
  })

  it('doesn’t count a refused subscription lookup, whatever type the ledger has', async () => {
    await seedPurchase('commercial_perpetual')
    paddle = (url) =>
      Promise.resolve(
        url.includes('/transactions/') ? Response.json({ data: { subscription_id: 'sub_1' } }) : forbidden(),
      )

    expect(await validate()).toEqual(upstreamError)
  })
})

describe('the other ways a lookup goes wrong, for a one-time purchase the ledger knows', () => {
  beforeEach(() => seedPurchase('commercial_perpetual'))

  it('a 404 is still invalid: Paddle says there’s no such purchase', async () => {
    paddle = () => Promise.resolve(Response.json({ error: { code: 'not_found' } }, { status: 404 }))

    expect(await validate()).toMatchObject({ status: 200, body: { status: 'invalid' } })
  })

  it.each([400, 401, 429, 500, 503])('a %i is still 502', async (status) => {
    paddle = () => Promise.resolve(Response.json({ error: { code: 'some_code' } }, { status }))

    expect(await validate()).toEqual(upstreamError)
  })

  it('a timeout is still 502', async () => {
    paddle = () => Promise.reject(new DOMException('The operation timed out.', 'TimeoutError'))

    expect(await validate()).toEqual(upstreamError)
  })
})

describe('the log line for a refused lookup', () => {
  it.each([
    ['Paddle’s error code', forbidden, 'HTTP 403 for transaction (forbidden)'],
    ['a block page', () => new Response('<html>Blocked</html>', { status: 403 }), '(not JSON)'],
    ['JSON without a code', () => Response.json(null, { status: 403 }), '(no error code)'],
    [
      'a code that carries an id',
      () => Response.json({ error: { code: transactionId } }, { status: 403 }),
      '(no error code)',
    ],
    [
      'a server error',
      () => Response.json({ error: { code: 'internal_error' } }, { status: 500 }),
      'HTTP 500 for transaction (internal_error)',
    ],
  ])('names the status and %s, and nothing about the customer', async (_, answer, expected) => {
    await seedPurchase('commercial_perpetual')
    paddle = () => Promise.resolve(answer())

    await validate()

    const lines = logged.join('\n')
    expect(lines).toContain(expected)
    for (const secret of [transactionId, 'Test Org', 'buyer@example.com', 'CMDR-TEST']) {
      expect(lines).not.toContain(secret)
    }
  })
})
