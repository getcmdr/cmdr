import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { app } from '../index'
import { createSqliteD1, type SqliteD1 } from '../sqlite-d1-test-helper'
import { getLicenseDescription } from '../email/license'
import type { LicenseListing } from './admin-licenses'
import { backupLicenseLedger, type LicenseBackup } from './license-backup'
import {
  issuanceStaleAfterMs,
  ledgerStoresUpdateWindows,
  loadPaddleLicenseFacts,
  recordIssuedCodes,
} from './license-issuance'

/**
 * Every path that reads or writes an update window, on a real SQLite, against the ledger as it is
 * before AND after migration `0037`: the migration and the deploy may land in either order, and a
 * purchase in between must not notice.
 */

const mail = vi.hoisted(() => ({ send: vi.fn(() => Promise.resolve()) }))
vi.mock('../email/send', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../email/send')>()),
  sendEmail: mail.send,
}))

const webhookSecret = 'test-webhook-secret'
const adminToken = 'test-admin-token'
const nonce = '0123456789abcdef0123456789abcdef'
const today = '2026-12-28'

const schemas = [
  { name: 'before the migration', before: '0037' as string | undefined, migrated: false },
  { name: 'after the migration', before: undefined, migrated: true },
]

/** The words of the last email sent, which is the license email in every test here. */
function mailedText(): string {
  const [, message] = mail.send.mock.lastCall as unknown as [string, { text: string }]
  return message.text
}

function createKv() {
  const store = new Map<string, string>()
  const kv = {
    get: (key: string, type?: string) => {
      const raw = store.get(key) ?? null
      return Promise.resolve(type === 'json' && raw !== null ? (JSON.parse(raw) as unknown) : raw)
    },
    put: (key: string, value: string) => {
      store.set(key, value)
      return Promise.resolve()
    },
    delete: (key: string) => {
      store.delete(key)
      return Promise.resolve()
    },
    list: () => Promise.resolve({ keys: [...store.keys()].map((name) => ({ name })), list_complete: true }),
  } as unknown as KVNamespace
  return { kv, store }
}

function setUp(before: string | undefined) {
  const db = createSqliteD1({ before })
  const { kv, store } = createKv()
  const env = {
    LICENSE_CODES: kv,
    TELEMETRY_DB: db.d1,
    // ❌ TEST ONLY: the app's second dev key, public on purpose (`license.test.ts`).
    ED25519_PRIVATE_KEY: Array.from(new TextEncoder().encode('cmdr-TEST-ONLY-dev-license-key-2'), (byte) =>
      byte.toString(16).padStart(2, '0'),
    ).join(''),
    PADDLE_WEBHOOK_SECRET_SANDBOX: webhookSecret,
    PADDLE_API_KEY_SANDBOX: 'test-paddle-key',
    PADDLE_ENVIRONMENT: 'sandbox',
    PRICE_ID_COMMERCIAL_PERPETUAL: 'pri_perpetual',
    SMTP2GO_API_KEY: 'test-smtp2go-key',
    PRODUCT_NAME: 'Cmdr',
    SUPPORT_EMAIL: 'support@example.com',
    ADMIN_API_TOKEN: adminToken,
  }
  return { ...db, env, store }
}
type Setup = ReturnType<typeof setUp>

/** The subscription Paddle reports, per test. Null: a one-time purchase. */
let subscription: { status: string; endsAt: string | null } | null = null

function paddleFetch(input: RequestInfo | URL): Promise<Response> {
  const url = input instanceof Request ? input.url : input.toString()
  const answer = (data: unknown) => Promise.resolve(Response.json({ data }))
  if (url.includes('/customers/')) return answer({ email: 'buyer@example.com', name: 'Test Buyer' })
  const id = new URL(url).pathname.split('/').at(-1)
  if (url.includes('/transactions/')) {
    return answer({
      id,
      status: 'completed',
      customer_id: 'ctm_1',
      subscription_id: subscription ? 'sub_1' : null,
    })
  }
  if (url.includes('/subscriptions/')) {
    return answer({
      id,
      status: subscription?.status,
      current_billing_period: subscription?.endsAt ? { ends_at: subscription.endsAt } : null,
    })
  }
  return Promise.reject(new Error(`Not stubbed: ${url}`))
}

beforeEach(() => {
  vi.useFakeTimers({ toFake: ['Date'], now: new Date(`${today}T10:00:00.000Z`) })
  vi.stubGlobal('fetch', vi.fn(paddleFetch))
  vi.spyOn(console, 'log').mockImplementation(() => undefined)
  vi.spyOn(console, 'error').mockImplementation(() => undefined)
  subscription = null
  mail.send.mockReset()
  mail.send.mockResolvedValue(undefined)
})

afterEach(() => {
  vi.useRealTimers()
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

async function deliverPurchase(env: Setup['env'], transactionId = 'txn_1') {
  const body = JSON.stringify({
    event_id: 'evt_1',
    event_type: 'transaction.completed',
    data: { id: transactionId, customer_id: 'ctm_1', items: [{ price: { id: 'pri_perpetual' }, quantity: 1 }] },
  })
  const ts = String(Math.floor(Date.now() / 1000))
  const encoder = new TextEncoder()
  const key = await crypto.subtle.importKey(
    'raw',
    encoder.encode(webhookSecret),
    { name: 'HMAC', hash: 'SHA-256' },
    false,
    ['sign'],
  )
  const mac = new Uint8Array(await crypto.subtle.sign('HMAC', key, encoder.encode(`${ts}:${body}`)))
  const h1 = Array.from(mac, (byte) => byte.toString(16).padStart(2, '0')).join('')
  const response = await app.request(
    '/webhook/paddle',
    { method: 'POST', headers: { 'Paddle-Signature': `ts=${ts};h1=${h1}` }, body },
    env,
  )
  return { status: response.status, body: await response.json<{ status?: string }>() }
}

type Json = Record<string, unknown>

async function post(env: Setup['env'], path: string, body: Json): Promise<{ status: number; body: Json }> {
  const response = await app.request(
    path,
    { method: 'POST', headers: { Authorization: `Bearer ${adminToken}` }, body: JSON.stringify(body) },
    env,
  )
  return { status: response.status, body: await response.json<Json>() }
}

/** `/validate` the way both signed formats and the plain body answer it, checked to agree. */
async function validate(env: Setup['env'], transactionId: string): Promise<Json> {
  const legacy = await post(env, '/validate', { transactionId, nonce })
  const keyed = await post(env, '/validate', { transactionId, nonce, trustedKids: ['k1', 'k2'] })
  const { signedAnswer, ...plain } = legacy.body
  const signedOf = (answer: unknown) => JSON.parse(atob((answer as { payload: string }).payload)) as Json
  const meta = { transactionId, nonce, signedAt: expect.any(String) as string }
  expect(signedOf(signedAnswer)).toEqual({ ...plain, ...meta })
  expect(signedOf(keyed.body.signedAnswer)).toEqual({ ...plain, ...meta, kid: 'k1' })
  return plain
}

async function mint(env: Setup['env'], body: Json = {}) {
  return await post(env, '/admin/generate', { email: 'test_user_1@example.com', note: 'evaluation', ...body })
}

async function setWindow(env: Setup['env'], transactionId: string, body: Json, token = adminToken) {
  const response = await app.request(
    `/admin/licenses/${transactionId}/updates-until`,
    { method: 'PUT', headers: { Authorization: `Bearer ${token}` }, body: JSON.stringify(body) },
    env,
  )
  return { status: response.status, body: await response.json<Json>() }
}

async function listing(env: Setup['env']): Promise<LicenseListing> {
  const response = await app.request('/admin/licenses', { headers: { Authorization: `Bearer ${adminToken}` } }, env)
  expect(response.status).toBe(200)
  return await response.json()
}

async function backup(env: Setup['env']): Promise<LicenseBackup> {
  const put = vi.fn(() => Promise.resolve())
  await backupLicenseLedger({ ...env, ERROR_REPORTS_BUCKET: { put } as unknown as R2Bucket }, new Date())
  const [, body] = put.mock.calls[0] as unknown as [string, string]
  return JSON.parse(body) as LicenseBackup
}

function storedWindow(sqlite: SqliteD1['sqlite'], id: string): unknown {
  return sqlite.prepare('SELECT * FROM license_issuance WHERE transaction_id = ?').get(id)?.updates_until
}

function insertRow(sqlite: SqliteD1['sqlite'], row: { id: string; source: string; issuedAt: string | null }) {
  sqlite
    .prepare(
      `INSERT INTO license_issuance (transaction_id, source, short_codes, license_type, claimed_at, issued_at, note)
       VALUES (?, ?, '[]', 'commercial_perpetual', '2026-12-20T10:00:00.000Z', ?, 'test')`,
    )
    .run(row.id, row.source, row.issuedAt)
}

describe.each(schemas)('update windows $name', ({ before, migrated }) => {
  describe('ledgerStoresUpdateWindows', () => {
    it('knows whether the column is there on an empty ledger', async () => {
      expect(await ledgerStoresUpdateWindows(setUp(before).d1)).toBe(migrated)
    })

    it('knows it on a ledger with rows', async () => {
      const { d1, sqlite } = setUp(before)
      insertRow(sqlite, { id: 'manual-A', source: 'manual', issuedAt: '2026-12-20T10:00:00.000Z' })
      insertRow(sqlite, { id: 'txn_b', source: 'paddle', issuedAt: null })
      expect(await ledgerStoresUpdateWindows(d1)).toBe(migrated)
    })
  })

  it('a purchase is fulfilled, validates, and lists with a year of updates', async () => {
    const { env, sqlite } = setUp(before)

    expect(await deliverPurchase(env)).toMatchObject({ status: 200, body: { status: 'ok' } })

    expect(mail.send).toHaveBeenCalledTimes(1)
    expect(storedWindow(sqlite, 'txn_1')).toBe(migrated ? '2027-12-28' : undefined)
    expect(await validate(env, 'txn_1')).toEqual({
      status: 'active',
      type: 'commercial_perpetual',
      organizationName: null,
      expiresAt: null,
      updatesUntil: '2027-12-28',
    })
    expect((await listing(env)).licenses[0]).toMatchObject({ state: 'active', updatesUntil: '2027-12-28' })
    expect((await backup(env)).licenses[0].updatesUntil).toBe('2027-12-28')
  })

  it('a second delivery and a resend after a lost email issue nothing new and keep the window', async () => {
    const { env, store, sqlite } = setUp(before)
    mail.send.mockRejectedValueOnce(new Error('no mail today'))
    expect((await deliverPurchase(env)).status).toBe(500)
    const codes = [...store.keys()]
    const window = storedWindow(sqlite, 'txn_1')

    vi.setSystemTime(Date.now() + issuanceStaleAfterMs + 1000)
    expect(await deliverPurchase(env)).toMatchObject({ status: 200, body: { status: 'ok' } })
    expect(await deliverPurchase(env)).toMatchObject({ status: 200, body: { status: 'already_processed' } })

    expect([...store.keys()]).toEqual(codes)
    expect(storedWindow(sqlite, 'txn_1')).toBe(window)
    expect(await validate(env, 'txn_1')).toMatchObject({ updatesUntil: '2027-12-28' })
  })

  it('answers "forever" for a running subscription, which has no window of its own', async () => {
    const { env } = setUp(before)
    await deliverPurchase(env)
    subscription = { status: 'active', endsAt: '2027-01-28T10:00:00.000Z' }

    expect(await validate(env, 'txn_1')).toEqual({
      status: 'active',
      type: 'commercial_subscription',
      organizationName: null,
      expiresAt: '2027-01-28T10:00:00.000Z',
      updatesUntil: null,
    })
  })

  it('keeps a canceled subscription entitled until its paid period is over, as Paddle does', async () => {
    const { env } = setUp(before)
    await deliverPurchase(env)
    // Canceling for the end of the period leaves it `active` in Paddle until that day.
    subscription = { status: 'active', endsAt: '2028-01-28T10:00:00.000Z' }

    expect(await validate(env, 'txn_1')).toMatchObject({ status: 'active', updatesUntil: null })
  })

  it('answers the last paid day once a subscription has ended, never the end of its first year', async () => {
    const { env } = setUp(before)
    await deliverPurchase(env)
    // Renewed twice, so its updates ran well past the window the purchase got (2027-12-28).
    for (const status of ['canceled', 'paused']) {
      subscription = { status, endsAt: '2029-01-28T10:00:00.000Z' }
      expect(await validate(env, 'txn_1')).toEqual({
        status: 'expired',
        type: 'commercial_subscription',
        organizationName: null,
        expiresAt: '2029-01-28T10:00:00.000Z',
        updatesUntil: '2029-01-28',
      })
    }
  })

  it('says nothing about updates for an ended subscription whose last period Paddle no longer names', async () => {
    const { env } = setUp(before)
    await deliverPurchase(env)
    subscription = { status: 'canceled', endsAt: null }

    const answer = await validate(env, 'txn_1')

    expect(answer).toMatchObject({ status: 'expired', type: 'commercial_subscription' })
    expect(answer).not.toHaveProperty('updatesUntil')
  })

  it('says nothing about updates for a purchase the ledger never saw or never dated', async () => {
    const { env, sqlite } = setUp(before)
    insertRow(sqlite, { id: 'txn_claimed', source: 'paddle', issuedAt: null })

    for (const id of ['txn_unknown', 'txn_claimed']) {
      const answer = await validate(env, id)
      expect(answer.status).toBe('active')
      expect(answer).not.toHaveProperty('updatesUntil')
    }
    const [row] = (await listing(env)).licenses
    expect(row).not.toHaveProperty('updatesUntil')
  })

  it('says nothing about updates on an invalid answer', async () => {
    const { env, sqlite } = setUp(before)
    insertRow(sqlite, { id: 'txn_refunded', source: 'paddle', issuedAt: '2026-12-20T10:00:00.000Z' })
    sqlite.exec(`UPDATE license_issuance SET revoked_at = '2026-12-21T10:00:00.000Z'`)

    for (const id of ['txn_refunded', 'manual-NOSUCHID']) {
      expect(await validate(env, id)).toEqual({
        status: 'invalid',
        type: null,
        organizationName: null,
        expiresAt: null,
      })
    }
  })

  it('mints with a year by default, validates it, and revokes it', async () => {
    const { env, sqlite } = setUp(before)

    const minted = await mint(env)

    expect(minted).toMatchObject({ status: 200, body: { updatesUntil: '2027-12-28' } })
    const id = minted.body.transactionId as string
    expect(storedWindow(sqlite, id)).toBe(migrated ? '2027-12-28' : undefined)
    expect(await validate(env, id)).toMatchObject({ status: 'active', updatesUntil: '2027-12-28' })
    expect((await listing(env)).licenses[0].updatesUntil).toBe('2027-12-28')

    expect(await post(env, '/admin/revoke', { code: minted.body.code })).toMatchObject({ body: { status: 'revoked' } })
    expect(await validate(env, id)).not.toHaveProperty('updatesUntil')
  })

  it('counts the default year from a backdated issue date', async () => {
    const { env } = setUp(before)
    const minted = await mint(env, { issuedAt: '2026-03-14T09:30:00.000Z' })
    expect(minted).toMatchObject({ status: 200, body: { updatesUntil: '2027-03-14' } })
    expect(await validate(env, minted.body.transactionId as string)).toMatchObject({ updatesUntil: '2027-03-14' })
  })

  it('gives a license with a term longer than a year updates for its whole term', async () => {
    const { env, sqlite } = setUp(before)

    const minted = await mint(env, { expiresAt: '2029-06-30T23:59:59.999Z' })

    expect(minted).toMatchObject({ status: 200, body: { updatesUntil: '2029-06-30' } })
    const id = minted.body.transactionId as string
    expect(storedWindow(sqlite, id)).toBe(migrated ? '2029-06-30' : undefined)
    expect(await validate(env, id)).toMatchObject({ updatesUntil: '2029-06-30' })
    expect((await listing(env)).licenses[0].updatesUntil).toBe('2029-06-30')
    expect((await backup(env)).licenses[0].updatesUntil).toBe('2029-06-30')
  })

  it('gives a license with a shorter term the year', async () => {
    const { env } = setUp(before)
    expect(await mint(env, { expiresAt: '2027-03-31T23:59:59.999Z' })).toMatchObject({
      body: { updatesUntil: '2027-12-28' },
    })
  })

  it('reads a longer term off a row nobody wrote a window for, like one the previous Worker minted', async () => {
    const { env, sqlite } = setUp(before)
    insertRow(sqlite, { id: 'manual-GAP', source: 'manual', issuedAt: '2026-12-20T10:00:00.000Z' })
    sqlite.exec(`UPDATE license_issuance SET expires_at = '2029-06-30T23:59:59.999Z'`)
    expect(await validate(env, 'manual-GAP')).toMatchObject({ updatesUntil: '2029-06-30' })
  })

  it('emails "one year of updates" for the year that starts today, bought or hand-issued', async () => {
    const { env } = setUp(before)
    const line = getLicenseDescription('commercial_perpetual')
    await deliverPurchase(env)
    expect(mailedText()).toContain(line)
    await mint(env, { sendEmail: true })
    expect(mailedText()).toContain(line)
  })

  it('emails the last day of a year that started earlier', async () => {
    const { env } = setUp(before)
    expect((await mint(env, { sendEmail: true, issuedAt: '2026-03-14T09:30:00.000Z' })).status).toBe(200)
    expect(mailedText()).toContain('updates until 2027-03-14')
    expect(mailedText()).not.toContain('one year of updates')
  })

  it('takes the default year spelled out, whatever the schema', async () => {
    const { env } = setUp(before)
    expect(await mint(env, { updatesUntil: '2027-12-28' })).toMatchObject({
      status: 200,
      body: { updatesUntil: '2027-12-28' },
    })
  })

  it.each(['soon', '', '2028-02-30', '2028-01-01T00:00:00.000Z', 20280101, true, 'forever', '2026-12-27'])(
    'refuses the window %j and writes nothing',
    async (updatesUntil) => {
      const { env, sqlite, store } = setUp(before)
      expect((await mint(env, { updatesUntil })).status).toBe(400)
      expect(sqlite.prepare('SELECT * FROM license_issuance').all()).toEqual([])
      expect(store.size).toBe(0)
    },
  )

  it('takes a window that ends on the issue day', async () => {
    const { env } = setUp(before)
    const request = { issuedAt: '2027-12-28T00:00:00.000Z', updatesUntil: '2027-12-28' }
    vi.setSystemTime(new Date('2028-06-01T00:00:00.000Z'))
    expect((await mint(env, request)).status).toBe(migrated ? 200 : 503)
  })

  it('exempts nothing it was not told to', async () => {
    const { env, sqlite } = setUp(before)
    insertRow(sqlite, { id: 'manual-UNSET', source: 'manual', issuedAt: '2026-12-20T10:00:00.000Z' })
    expect(await validate(env, 'manual-UNSET')).toMatchObject({ updatesUntil: '2027-12-20' })
  })
})

describe('only once the column is there', () => {
  it('counts the column as there when the first row holds NULL, which is a value and not an absence', async () => {
    const { d1, sqlite } = setUp(undefined)
    insertRow(sqlite, { id: 'manual-FOREVER', source: 'manual', issuedAt: '2026-12-20T10:00:00.000Z' })
    sqlite.exec('UPDATE license_issuance SET updates_until = NULL')
    expect(await ledgerStoresUpdateWindows(d1)).toBe(true)
  })

  it.each([null, '2030-06-30'])('mints with the window %j and carries it everywhere', async (updatesUntil) => {
    const { env, sqlite } = setUp(undefined)

    const minted = await mint(env, { updatesUntil })

    expect(minted.status).toBe(200)
    expect(minted.body.updatesUntil).toBe(updatesUntil)
    const id = minted.body.transactionId as string
    expect(storedWindow(sqlite, id)).toBe(updatesUntil)
    expect((await validate(env, id)).updatesUntil).toBe(updatesUntil)
    expect((await listing(env)).licenses[0].updatesUntil).toBe(updatesUntil)
    expect((await backup(env)).licenses[0].updatesUntil).toBe(updatesUntil)
  })

  it.each([
    [null, 'updates forever'],
    ['2030-06-30', 'updates until 2030-06-30'],
  ])('emails the window %j as "%s", never as a year', async (updatesUntil, words) => {
    const { env } = setUp(undefined)
    expect((await mint(env, { updatesUntil, sendEmail: true })).body.emailed).toBe(true)
    expect(mailedText()).toContain(words)
    expect(mailedText()).not.toContain('one year')
  })

  it('refuses such a window before the migration, before anything is written', async () => {
    for (const updatesUntil of [null, '2030-06-30']) {
      const { env, sqlite, store } = setUp('0037')
      expect((await mint(env, { updatesUntil, sendEmail: true })).status).toBe(503)
      expect(sqlite.prepare('SELECT * FROM license_issuance').all()).toEqual([])
      expect(store.size).toBe(0)
      expect(mail.send).not.toHaveBeenCalled()
    }
  })

  it("answers a purchase's stored window over the derived year", async () => {
    const { env, sqlite } = setUp(undefined)
    await deliverPurchase(env)
    sqlite.exec(`UPDATE license_issuance SET updates_until = '2029-12-28'`)
    expect(await validate(env, 'txn_1')).toMatchObject({ updatesUntil: '2029-12-28' })
  })

  it('reads a garbled window as the year, never as forever', async () => {
    const { d1, sqlite } = setUp(undefined)
    insertRow(sqlite, { id: 'txn_garbled', source: 'paddle', issuedAt: '2026-12-20T10:00:00.000Z' })
    sqlite.exec(`UPDATE license_issuance SET updates_until = 'garbage'`)
    expect((await loadPaddleLicenseFacts(d1, 'txn_garbled')).updatesUntil).toBe('2027-12-20')
  })
})

describe('PUT /admin/licenses/:transactionId/updates-until', () => {
  function withLicenses(before?: string) {
    const setup = setUp(before)
    const issuedAt = '2026-12-20T10:00:00.000Z'
    insertRow(setup.sqlite, { id: 'manual-A', source: 'manual', issuedAt })
    insertRow(setup.sqlite, { id: 'manual-B', source: 'manual', issuedAt })
    insertRow(setup.sqlite, { id: 'txn_1', source: 'paddle', issuedAt })
    return setup
  }

  it('sets one hand-issued license to forever and back, and says what it was', async () => {
    const { env, sqlite } = withLicenses()

    expect(await setWindow(env, 'manual-A', { updatesUntil: null })).toEqual({
      status: 200,
      body: { transactionId: 'manual-A', previous: '2027-12-20', updatesUntil: null },
    })
    expect((await validate(env, 'manual-A')).updatesUntil).toBeNull()
    expect([storedWindow(sqlite, 'manual-B'), storedWindow(sqlite, 'txn_1')]).toEqual(['unset', 'unset'])

    expect(await setWindow(env, 'manual-A', { updatesUntil: '2027-12-20' })).toEqual({
      status: 200,
      body: { transactionId: 'manual-A', previous: null, updatesUntil: '2027-12-20' },
    })
    expect((await validate(env, 'manual-A')).updatesUntil).toBe('2027-12-20')
  })

  it.each([{}, { updatesUntil: 'forever' }, { updatesUntil: '2028-02-30' }, { updatesUntil: '' }])(
    'refuses %j, ❌ never reading a missing window as forever',
    async (body) => {
      const { env, sqlite } = withLicenses()
      expect((await setWindow(env, 'manual-A', body)).status).toBe(400)
      expect(storedWindow(sqlite, 'manual-A')).toBe('unset')
    },
  )

  it('refuses a day before the updates the license comes with', async () => {
    const { env, sqlite } = withLicenses()
    expect((await setWindow(env, 'manual-A', { updatesUntil: '2027-12-19' })).status).toBe(400)
    sqlite.exec(`UPDATE license_issuance SET expires_at = '2029-06-30T23:59:59.999Z'`)
    expect((await setWindow(env, 'manual-A', { updatesUntil: '2029-06-29' })).status).toBe(400)
    expect(storedWindow(sqlite, 'manual-A')).toBe('unset')
  })

  it('refuses a purchase, an unknown license, and anyone without the token', async () => {
    const { env, sqlite } = withLicenses()
    expect((await setWindow(env, 'txn_1', { updatesUntil: null })).status).toBe(400)
    expect((await setWindow(env, 'manual-NOSUCHID', { updatesUntil: null })).status).toBe(404)
    expect((await setWindow(env, 'manual-A', { updatesUntil: null }, 'wrong')).status).toBe(401)
    expect(sqlite.prepare('SELECT DISTINCT updates_until FROM license_issuance').all()).toEqual([
      { updates_until: 'unset' },
    ])
  })

  it('says so when the ledger has nowhere to keep it yet', async () => {
    const { env } = withLicenses('0037')
    expect((await setWindow(env, 'manual-A', { updatesUntil: null })).status).toBe(503)
  })
})

describe('recordIssuedCodes', () => {
  it('stores the codes even when the window write fails, and says so in the log', async () => {
    const { d1, sqlite } = setUp(undefined)
    insertRow(sqlite, { id: 'txn_1', source: 'paddle', issuedAt: null })
    const flaky = {
      prepare: (sql: string) => {
        if (sql.includes('updates_until')) throw new Error('D1 hiccup')
        return d1.prepare(sql)
      },
    } as unknown as D1Database

    await recordIssuedCodes(flaky, {
      transactionId: 'txn_1',
      shortCodes: ['CMDR-2345-6789-ABCD'],
      quantity: 1,
      licenseType: 'commercial_perpetual',
      customerEmail: 'buyer@example.com',
      organizationName: null,
      issuedAt: '2026-12-28T10:00:00.000Z',
    })

    expect(sqlite.prepare('SELECT short_codes, updates_until FROM license_issuance').get()).toEqual({
      short_codes: '["CMDR-2345-6789-ABCD"]',
      updates_until: 'unset',
    })
    expect(console.error).toHaveBeenCalled()
  })
})
