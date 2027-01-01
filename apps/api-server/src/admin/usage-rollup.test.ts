/**
 * The nightly usage rollup against a REAL SQLite, seeded through the `/heartbeat` INSERTs. The claim under
 * test is that its stored answers are the live endpoints' answers, field for field, and that a failed, late,
 * or repeated run never leaves wrong numbers looking right.
 */
/* eslint-disable-next-line no-restricted-imports -- Node-side test; reads the real wrangler.toml. */
import { readFileSync } from 'node:fs'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import worker, { app } from '../index'
import { createSqliteD1, type SqliteD1 } from '../sqlite-d1-test-helper'
import { insertEventsSql, insertHeartbeatSql, upsertInstallSummarySql } from '../telemetry/heartbeat'
import type { Bindings } from '../types'
import { queryActiveInstalls, type ActiveInstallsResponse } from './active-installs'
import { queryFeatureUsage } from './feature-usage'
import { buildDateList, shiftDate } from './funnel'
import {
  ROLLUP_CRON,
  checkUsageRollupFreshness,
  handleUsageRollup,
  isStale,
  runUsageRollup,
  type FeatureUsageRollup,
  type RollupResponse,
} from './usage-rollup'

type DatabaseSync = SqliteD1['sqlite']

const adminToken = 'test-admin-token-secret'
const now = new Date('2026-12-20T03:45:00.000Z')
const today = '2026-12-20'
const dayMs = 86_400_000

/** A small seeded generator (mulberry32), so a failure reproduces. */
function random(seed: number): () => number {
  let state = seed
  return () => {
    state = (state + 0x6d2b79f5) | 0
    let t = Math.imul(state ^ (state >>> 15), 1 | state)
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t
    return ((t ^ (t >>> 14)) >>> 0) / 4_294_967_296
  }
}

let eventSeq = 0

function addEvent(db: DatabaseSync, id: string, name: string, occurredAt: string, props: object): void {
  eventSeq += 1
  db.prepare(insertEventsSql).run(
    id,
    JSON.stringify([[name, occurredAt, JSON.stringify(props), '1.2.3', `evt-${String(eventSeq)}`]]),
  )
}

interface Beat {
  id: string
  at: string
  version?: string
  os?: string | null
  uptime?: number | null
}

function addBeat(db: DatabaseSync, { id, at, version = '0.60.0', os = 'macos', uptime = 10_800 }: Beat): void {
  db.prepare(insertHeartbeatSql).run(id, version, 'macOS 26.0', 'aarch64', 'release', null, uptime, null, null, at, os)
  db.prepare(upsertInstallSummarySql).run(id, at, null, null)
}

const eventKinds: [string, string, string[]][] = [
  ['pane_navigated', 'volume_kind', ['local', 'smb', 'archive', 'mtp', 'sftp']],
  ['search_used', 'mode', ['regex', 'filename', 'ai']],
  ['ask_cmdr_turn', 'outcome', ['answered', 'failed']],
  ['suggestion_group_proposed', 'verb', ['rename', 'move', 'add_server']],
  ['suggestion_group_approved', 'verb', ['rename', 'trash']],
  ['file_transfer_completed', 'kind', ['copy']],
  ['delete_used', 'kind', ['trash']],
  ['tab_opened', 'kind', ['new']],
  ['not_mapped', 'kind', ['x']],
]

/** 240 days of installs that come, go, upgrade, and use features, with times on and around every midnight. */
function seeded(seed = 1): SqliteD1 {
  const store = createSqliteD1()
  const db = store.sqlite
  const next = random(seed)
  const pick = <T>(items: readonly T[]): T => items[Math.floor(next() * items.length)]
  const end = now.getTime()
  db.exec('BEGIN')
  for (let i = 0; i < 60; i++) {
    const id = `anal_${String(i)}`
    const firstDay = Math.floor(next() * 240)
    const lastDay = Math.floor(next() * firstDay)
    const activity = next()
    for (let daysAgo = firstDay; daysAgo >= lastDay; daysAgo--) {
      if (next() > activity) continue
      const day = new Date(end - daysAgo * dayMs).toISOString().slice(0, 10)
      const version = `0.${String(9 + Math.floor((240 - daysAgo) / 30))}.${String(Math.floor(next() * 2))}`
      const times = [...new Set([pick(['00:00:00', '08:30:00']), pick(['12:00:00', '23:59:59'])])]
      for (const time of times) {
        if (new Date(`${day}T${time}Z`).getTime() > end) continue
        addBeat(db, {
          id,
          at: `${day} ${time}`,
          version: next() > 0.9 ? '0.9.0' : version,
          os: pick(['macos', 'macos', null, 'windows']),
          uptime: pick([null, 60, 10_800]),
        })
        const [name, prop, values] = pick(eventKinds)
        const occurredAt = `${day}T${time}.${pick(['000', '999'])}Z`
        addEvent(db, id, name, occurredAt, next() > 0.95 ? {} : { [prop]: pick(values) })
      }
    }
  }
  db.exec('COMMIT')
  return store
}

function bindings(d1: D1Database, overrides: object = {}): Bindings {
  return { TELEMETRY_DB: d1, ADMIN_API_TOKEN: adminToken, ...overrides } as unknown as Bindings
}

async function ask<T>(d1: D1Database, name: string): Promise<RollupResponse<T>> {
  const res = await app.request(
    `/admin/usage-rollup/${name}`,
    { headers: { Authorization: `Bearer ${adminToken}` } },
    bindings(d1),
  )
  expect(res.status).toBe(200)
  return res.json()
}

/** What the live endpoints answer for everything the rollup stores, in the rollup's shape. */
async function expectRollupToMatchLive(d1: D1Database, on: string): Promise<void> {
  const at = new Date(`${on}T12:00:00.000Z`)
  const live = await queryActiveInstalls(d1, buildDateList(181, at))
  const stored = await ask<ActiveInstallsResponse>(d1, 'active-installs')
  expect(stored.data).toEqual({ ...live, days: live.days.slice(0, -1) })

  for (const [range, days] of [
    ['7d', 7],
    ['30d', 30],
    ['90d', 90],
  ] as const) {
    const window = async (endsBefore: string) => {
      const since = new Date(`${shiftDate(endsBefore, -days)}T00:00:00.000Z`)
      const until = new Date(`${endsBefore}T00:00:00.000Z`)
      const answer = await queryFeatureUsage(d1, { since, until })
      return { range, since: since.toISOString(), until: until.toISOString(), ...answer }
    }
    const { data } = await ask<FeatureUsageRollup>(d1, `feature-usage-${range}`)
    expect(data).toEqual({ current: await window(on), previous: await window(shiftDate(on, -days)) })
    expect(data.current.activeInstalls).toBeGreaterThan(0)
    expect(data.current.features.some((f) => f.events > 0)).toBe(true)
  }
}

beforeEach(() => {
  vi.useFakeTimers({ now, toFake: ['Date'] })
  vi.spyOn(console, 'log').mockImplementation(() => undefined)
  vi.spyOn(console, 'error').mockImplementation(() => undefined)
})

afterEach(() => {
  vi.useRealTimers()
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

describe('the stored numbers', () => {
  it.each([1, 2, 3, 4, 5])('match the live endpoints field for field (seed %i)', async (seed) => {
    const { d1 } = seeded(seed)
    const run = await runUsageRollup(d1, now)
    expect(run.through).toBe('2026-12-19')
    await expectRollupToMatchLive(d1, today)
  })

  it('match on an empty database', async () => {
    const { d1 } = createSqliteD1()
    await runUsageRollup(d1, now)
    const live = await queryActiveInstalls(d1, buildDateList(181, now))
    expect((await ask<ActiveInstallsResponse>(d1, 'active-installs')).data.days).toEqual(live.days.slice(0, -1))
  })

  it('are the same after a second run: one row per answer, same bodies', async () => {
    const { d1, sqlite } = seeded()
    const rows = () => sqlite.prepare('SELECT * FROM usage_rollup ORDER BY name').all()
    await runUsageRollup(d1, now)
    const first = rows()
    await runUsageRollup(d1, now)
    expect(rows()).toEqual(first)
    expect(first).toHaveLength(4)
  })

  it('pick up late events, and lose a swept install, on the next run, after missed nights too', async () => {
    const { d1, sqlite } = seeded()
    await runUsageRollup(d1, now)
    for (const daysAgo of [1, 8, 31, 61, 91, 179]) {
      addEvent(sqlite, 'anal_late', 'search_used', new Date(now.getTime() - daysAgo * dayMs).toISOString(), {})
    }
    sqlite.exec(`DELETE FROM heartbeat WHERE anal_id = 'anal_1'; DELETE FROM analytics_event WHERE anal_id = 'anal_1';
      DELETE FROM install_summary WHERE anal_id = 'anal_1'`)

    await runUsageRollup(d1, new Date('2026-12-23T03:45:00.000Z'))
    await expectRollupToMatchLive(d1, '2026-12-23')
  })

  it('hold no install id', async () => {
    const { d1, sqlite } = seeded()
    await runUsageRollup(d1, now)
    for (const row of sqlite.prepare('SELECT body FROM usage_rollup').all()) expect(row.body).not.toContain('anal_')
  })
})

describe('a run that goes wrong', () => {
  /** `d1`, failing on its `failAt`th statement from now on. */
  function failing(d1: D1Database, failAt: number): D1Database {
    let count = 0
    const prepare = (sql: string) => {
      count += 1
      if (count === failAt) throw new Error('D1_ERROR: D1 DB is overloaded.')
      return d1.prepare(sql)
    }
    return { prepare, batch: d1.batch.bind(d1) } as unknown as D1Database
  }

  it('stops at the first error and keeps the last good numbers, with the day they cover', async () => {
    const { d1 } = seeded()
    await runUsageRollup(d1, now)
    const before = await ask(d1, 'active-installs')

    const tomorrow = new Date('2026-12-21T03:45:00.000Z')
    await expect(runUsageRollup(failing(d1, 20), tomorrow)).rejects.toThrow('overloaded')
    vi.setSystemTime(tomorrow)
    expect(await ask(d1, 'active-installs')).toEqual(before)
    vi.setSystemTime(new Date('2026-12-21T04:00:00.000Z'))
    expect(await ask(d1, 'active-installs')).toEqual({ ...before, stale: true })
  })

  it('stops past its row limit', async () => {
    const { d1, sqlite } = seeded()
    await expect(runUsageRollup(d1, now, { maxRowsRead: 50 })).rejects.toThrow('past its limit of 50')
    expect(sqlite.prepare('SELECT * FROM usage_rollup').all()).toEqual([])
  })

  it('never replaces newer numbers with older ones', async () => {
    const { d1 } = seeded()
    await runUsageRollup(d1, now)
    await runUsageRollup(d1, new Date('2026-12-18T03:45:00.000Z'))
    expect((await ask(d1, 'active-installs')).through).toBe('2026-12-19')
  })
})

describe('isStale', () => {
  it('expects yesterday from 04:00 UTC on, and the day before until then', () => {
    expect(isStale('2026-12-18', new Date('2026-12-20T03:59:59Z'))).toBe(false)
    expect(isStale('2026-12-18', new Date('2026-12-20T04:00:00Z'))).toBe(true)
    expect(isStale('2026-12-19', new Date('2026-12-20T04:00:00Z'))).toBe(false)
    expect(isStale('2026-12-17', new Date('2026-12-20T00:30:00Z'))).toBe(true)
  })
})

describe('the cron trigger', () => {
  function tick(cron: string, at: string): ScheduledController {
    return { cron, scheduledTime: Date.parse(at) } as ScheduledController
  }

  function stubHealthchecks(): { url: string; body: string }[] {
    const posts: { url: string; body: string }[] = []
    vi.stubGlobal('fetch', (url: string, init?: RequestInit) => {
      posts.push({ url, body: typeof init?.body === 'string' ? init.body : '' })
      return Promise.resolve(new Response('OK'))
    })
    return posts
  }

  const healthcheck = { HEALTHCHECKS_PING_URL: 'https://hc-ping.com/abc' }

  it('is one wrangler.toml schedules', () => {
    expect(readFileSync(new URL('../../wrangler.toml', import.meta.url), 'utf8')).toContain(`"${ROLLUP_CRON}"`)
  })

  it('fills the table once, and the later ticks of the day leave it alone', async () => {
    const { d1, sqlite } = seeded()
    const posts = stubHealthchecks()
    await worker.scheduled(tick(ROLLUP_CRON, '2026-12-20T03:45:00Z'), bindings(d1, healthcheck))
    const first = sqlite.prepare('SELECT computed_at FROM usage_rollup').all()
    expect(first).toHaveLength(4)
    await worker.scheduled(tick(ROLLUP_CRON, '2026-12-20T06:45:00Z'), bindings(d1, healthcheck))
    expect(sqlite.prepare('SELECT computed_at FROM usage_rollup').all()).toEqual(first)
    expect(posts).toEqual([])
  })

  it('still runs after a fill by hand earlier that night, which missed the evening’s late events', async () => {
    const { d1, sqlite } = seeded()
    await runUsageRollup(d1, new Date('2026-12-20T01:00:00Z'))
    addEvent(sqlite, 'anal_late', 'search_used', '2026-12-19T23:30:00.000Z', { mode: 'regex' })
    await handleUsageRollup(bindings(d1), now)
    await expectRollupToMatchLive(d1, today)
    expect((await ask(d1, 'active-installs')).computedAt).toBe(now.toISOString())
  })

  it('reruns when an answer is missing', async () => {
    const { d1, sqlite } = seeded()
    await runUsageRollup(d1, now)
    sqlite.exec(`DELETE FROM usage_rollup WHERE name = 'feature-usage-90d'`)
    await handleUsageRollup(bindings(d1), new Date('2026-12-20T06:45:00Z'))
    expect(sqlite.prepare('SELECT COUNT(*) AS n FROM usage_rollup').get()).toEqual({ n: 4 })
  })

  it('sends a failed run to healthchecks.io and the next digest', async () => {
    const { d1, sqlite } = seeded()
    const posts = stubHealthchecks()
    sqlite.exec('DROP TABLE usage_rollup')
    await worker.scheduled(tick(ROLLUP_CRON, '2026-12-20T03:45:00Z'), bindings(d1, healthcheck))
    expect(posts).toHaveLength(1)
    expect(posts[0].url).toBe('https://hc-ping.com/abc/fail')
    expect(posts[0].body).toContain('Usage rollup')
    const events = sqlite.prepare(`SELECT message FROM ops_events WHERE kind = 'cron-failure'`).all()
    expect(events).toHaveLength(1)
    expect(events[0].message).toContain('"Usage rollup"')
  })

  it('has its silence noticed at noon, when a run never happened', async () => {
    const { d1 } = seeded()
    const noon = new Date('2026-12-20T12:00:00Z')
    await expect(checkUsageRollupFreshness(bindings(d1), noon)).rejects.toThrow('no run has finished yet')
    await runUsageRollup(d1, new Date('2026-12-19T03:45:00Z'))
    await expect(checkUsageRollupFreshness(bindings(d1), noon)).rejects.toThrow('they end 2026-12-18')
    await runUsageRollup(d1, now)
    await expect(checkUsageRollupFreshness(bindings(d1), noon)).resolves.toBeUndefined()

    const posts = stubHealthchecks()
    await worker.scheduled(tick('0 */3 * * *', '2026-12-21T12:00:00Z'), bindings(d1, healthcheck))
    expect(posts.find((p) => p.url.endsWith('/fail'))?.body).toContain('Usage rollup freshness')
  })
})

describe('the routes', () => {
  const auth = { Authorization: `Bearer ${adminToken}` }

  it('need the admin token', async () => {
    const env = bindings(createSqliteD1().d1)
    expect((await app.request('/admin/usage-rollup/active-installs', {}, env)).status).toBe(401)
    expect((await app.request('/admin/usage-rollup/run', { method: 'POST' }, env)).status).toBe(401)
  })

  it('answer 404 before the first run and 400 for an unknown name', async () => {
    const env = bindings(createSqliteD1().d1)
    expect((await app.request('/admin/usage-rollup/active-installs', { headers: auth }, env)).status).toBe(404)
    expect((await app.request('/admin/usage-rollup/nope', { headers: auth }, env)).status).toBe(400)
  })

  it('run it on demand', async () => {
    const { d1 } = seeded()
    const res = await app.request('/admin/usage-rollup/run', { method: 'POST', headers: auth }, bindings(d1))
    expect(await res.json()).toMatchObject({ through: '2026-12-19' })
    expect((await ask(d1, 'active-installs')).stale).toBe(false)
  })
})
