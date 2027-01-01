import { Hono } from 'hono'
import { verifyAdminAuth } from '../admin-auth'
import { pause } from '../retry-pause'
import type { Bindings } from '../types'
import {
  activeInstallDaysSql,
  assembleActiveInstalls,
  newInstallsSql,
  readSinceFor,
  type ActiveInstallsResponse,
  type BeatRow,
  type NewInstallRow,
} from './active-installs'
import {
  assembleFeatureUsage,
  featureUsageDefinitions,
  featureUsageSql,
  seenEventsSql,
  toUsageRows,
  type EventRow,
  type FeatureUsageResponse,
  type UsageRow,
} from './feature-usage'
import { buildDateList, shiftDate } from './funnel'

/**
 * The nightly usage rollup: the answers of `/admin/active-installs` and `/admin/feature-usage` that the
 * dashboard shows, computed once a night into `usage_rollup` and served from there. Every run recomputes
 * everything from the source tables, so a missed night, a late event, and a swept install all heal on the
 * next run. `DETAILS.md` § Usage rollup.
 */

const usageRollup = new Hono<{ Bindings: Bindings }>()

/**
 * The rollup's own trigger in `wrangler.toml` (UTC). 03:45 leaves the day's last three-hour heartbeats time
 * to arrive; 06:45 and 09:45 retry a night that failed and do nothing after one that worked.
 */
export const ROLLUP_CRON = '45 3,6,9 * * *'

/** `ROLLUP_CRON`'s first tick, as the time part of an RFC 3339 UTC string. */
const firstTickTime = 'T03:45:00.000Z'

/** From this UTC hour on, last night's numbers are due, and older ones are stale. */
const dueHourUtc = 4

const ranges = { '7d': 7, '30d': 30, '90d': 90 } as const
type Range = keyof typeof ranges
const rangeNames = Object.keys(ranges) as Range[]

const activeInstallsName = 'active-installs'
const featureUsageName = (range: Range) => `feature-usage-${range}`
const rollupNames: readonly string[] = [activeInstallsName, ...rangeNames.map(featureUsageName)]

/** Half a year of complete days, plus today, which `assembleActiveInstalls` ends on and the rollup drops. */
const activeInstallsDays = 181

/**
 * How much one query reads at most, in days of rows, and the breather after it. D1 runs one query at a time
 * and refuses app traffic too once a 10-second window costs too much, so the work is many small reads.
 */
const eventChunkDays = 10
const beatChunkDays = 15
const pauseMs = 1_000

/** A run reads about a million rows (2027-01). Far past that, something is wrong: stop and alert. */
const defaultMaxRowsRead = 5_000_000

/** One range's two windows, as the dashboard compares them. */
export interface FeatureUsageRollup {
  /** The range's complete days ending on the rollup's `through`. */
  current: FeatureUsageResponse
  /** The same length right before it. */
  previous: FeatureUsageResponse
}

/** What `/admin/usage-rollup/:name` answers. */
export interface RollupResponse<T> {
  /** The last complete UTC day the numbers cover. */
  through: string
  /** When the run that computed them started, RFC 3339 UTC. */
  computedAt: string
  /** Whether newer numbers should exist by now: the nightly run failed or never ran. */
  stale: boolean
  data: T
}

export interface RollupRun {
  through: string
  queries: number
  rowsRead: number
  /** Rows the Worker parsed and folded: what its CPU time and memory grow with. */
  rowsReturned: number
  sqlMs: number
}

/** A run of whole UTC days: `since` inclusive, `until` exclusive, both `YYYY-MM-DD`. */
interface DaySpan {
  since: string
  until: string
}

function utcDay(time: Date): string {
  return time.toISOString().slice(0, 10)
}

function midnight(day: string): string {
  return `${day}T00:00:00.000Z`
}

/** Splits [`since`, `until`) into spans of at most `maxDays`, oldest first. */
function splitSpan({ since, until }: DaySpan, maxDays: number): DaySpan[] {
  const spans: DaySpan[] = []
  for (let start = since; start < until;) {
    const next = shiftDate(start, maxDays)
    const end = next < until ? next : until
    spans.push({ since: start, until: end })
    start = end
  }
  return spans
}

/** The current and previous window of each range, for a run on `today`. */
function featureWindows(today: string) {
  return rangeNames.map((range) => {
    const start = shiftDate(today, -ranges[range])
    return {
      range,
      current: { since: start, until: today },
      previous: { since: shiftDate(start, -ranges[range]), until: start },
    }
  })
}

/**
 * The spans to read events in. Every window starts and ends on a span's edge, so each event is read once and
 * counted in every window that holds its span.
 */
function eventSpans(windows: DaySpan[]): DaySpan[] {
  const edges = [...new Set(windows.flatMap((w) => [w.since, w.until]))].sort()
  return edges.slice(1).flatMap((until, i) => splitSpan({ since: edges[i], until }, eventChunkDays))
}

/** Runs the reads one at a time with a pause between, and stops the run at the first error or past `maxRowsRead`. */
function pacedReader(db: D1Database, maxRowsRead: number) {
  const totals = { queries: 0, rowsRead: 0, rowsReturned: 0, sqlMs: 0 }
  async function read<T>(sql: string, ...args: string[]): Promise<T[]> {
    if (totals.queries > 0) await pause(pauseMs)
    const statement = db.prepare(sql)
    const { results, meta } = await (args.length > 0 ? statement.bind(...args) : statement).all<T>()
    totals.queries += 1
    totals.rowsRead += meta.rows_read
    totals.rowsReturned += results.length
    totals.sqlMs += meta.duration
    if (totals.rowsRead > maxRowsRead) {
      throw new Error(
        `The usage rollup stopped: it read ${String(totals.rowsRead)} rows, past its limit of ${String(maxRowsRead)}`,
      )
    }
    return results
  }
  return { read, totals }
}

async function computeRollups(read: ReturnType<typeof pacedReader>['read'], now: Date): Promise<Map<string, unknown>> {
  const today = utcDay(now)
  const dates = buildDateList(activeInstallsDays, now)

  const beats: BeatRow[] = []
  for (const span of splitSpan({ since: readSinceFor(dates), until: today }, beatChunkDays)) {
    for (const row of await read<BeatRow>(activeInstallDaysSql, span.since, span.until)) beats.push(row)
  }
  const newInstalls = await read<NewInstallRow>(newInstallsSql, dates[0])
  const activeInstalls = assembleActiveInstalls(beats, newInstalls, dates)
  // Today has barely started: the rollup holds complete days only.
  const completeDays: ActiveInstallsResponse = { ...activeInstalls, days: activeInstalls.days.slice(0, -1) }

  const windows = featureWindows(today)
  const sql = featureUsageSql(featureUsageDefinitions, true)
  const chunks: { span: DaySpan; rows: UsageRow[] }[] = []
  for (const span of eventSpans(windows.flatMap((w) => [w.current, w.previous]))) {
    const rows = await read<EventRow>(sql, midnight(span.since), midnight(span.until))
    chunks.push({ span, rows: toUsageRows(featureUsageDefinitions, rows) })
  }
  const seen = await read<{ event: string; firstSeenAt: string }>(seenEventsSql(featureUsageDefinitions))
  const firstSeen = new Map(seen.map((row) => [row.event, row.firstSeenAt]))

  const usageIn = (range: Range, { since, until }: DaySpan): FeatureUsageResponse => {
    const rows = chunks.filter(({ span }) => span.since >= since && span.until <= until).flatMap((chunk) => chunk.rows)
    const active = new Set(beats.filter((b) => b.date >= since && b.date < until).map((b) => b.installId))
    return {
      range,
      since: midnight(since),
      until: midnight(until),
      activeInstalls: active.size,
      features: assembleFeatureUsage(featureUsageDefinitions, rows, firstSeen, true),
    }
  }

  return new Map<string, unknown>([
    [activeInstallsName, completeDays],
    ...windows.map(({ range, current, previous }): [string, FeatureUsageRollup] => [
      featureUsageName(range),
      { current: usageIn(range, current), previous: usageIn(range, previous) },
    ]),
  ])
}

/** Replaces one answer, unless a run for a later day already wrote it. */
const upsertRollupSql = `INSERT INTO usage_rollup (name, through, computed_at, body) VALUES (?1, ?2, ?3, ?4)
  ON CONFLICT (name) DO UPDATE SET through = excluded.through, computed_at = excluded.computed_at, body = excluded.body
   WHERE excluded.through >= usage_rollup.through`

/**
 * Recomputes every answer through yesterday and replaces the stored ones together. Any failure throws before
 * the write, so the last good answers stay, with the day they cover.
 */
export async function runUsageRollup(
  db: D1Database,
  now: Date,
  { maxRowsRead = defaultMaxRowsRead }: { maxRowsRead?: number } = {},
): Promise<RollupRun> {
  const through = shiftDate(utcDay(now), -1)
  const { read, totals } = pacedReader(db, maxRowsRead)
  const rollups = await computeRollups(read, now)
  await db.batch(
    [...rollups].map(([name, body]) =>
      db.prepare(upsertRollupSql).bind(name, through, now.toISOString(), JSON.stringify(body)),
    ),
  )
  const run = { through, ...totals }
  console.log('Usage rollup:', JSON.stringify(run))
  return run
}

/** The day the stored answers cover and when they were counted, or null when any of them is missing. */
async function storedRollup(db: D1Database): Promise<{ through: string; computedAt: string } | null> {
  const row = await db
    .prepare(`SELECT MIN(through) AS through, MIN(computed_at) AS computedAt, COUNT(*) AS answers FROM usage_rollup`)
    .first<{ through: string; computedAt: string; answers: number }>()
  return row !== null && row.answers >= rollupNames.length ? row : null
}

/**
 * The cron job: computes last night's numbers, or does nothing when an earlier tick already has. A run by hand
 * before the night's first tick doesn't count: the evening's last events were still on their way.
 */
export async function handleUsageRollup(env: Bindings, now: Date): Promise<void> {
  const stored = await storedRollup(env.TELEMETRY_DB)
  if (stored !== null && stored.computedAt >= `${utcDay(now)}${firstTickTime}`) return
  await runUsageRollup(env.TELEMETRY_DB, now)
}

/** Whether numbers through `through` are behind: last night's are due from `dueHourUtc` on. */
export function isStale(through: string, now: Date): boolean {
  const due = shiftDate(utcDay(now), now.getUTCHours() >= dueHourUtc ? -1 : -2)
  return through < due
}

/**
 * Throws when the numbers are behind. It runs on the three-hour trigger, so it also catches what the rollup
 * can't report itself: a trigger that never fired, or a run Cloudflare stopped at the CPU limit.
 */
export async function checkUsageRollupFreshness(env: Bindings, now: Date): Promise<void> {
  const stored = await storedRollup(env.TELEMETRY_DB)
  if (stored !== null && !isStale(stored.through, now)) return
  throw new Error(
    `The dashboard's usage numbers are behind: they end ${stored?.through ?? 'nowhere, since no run has finished yet'}. ` +
      'See apps/api-server/src/admin/DETAILS.md § Usage rollup.',
  )
}

usageRollup.get('/admin/usage-rollup/:name', async (c) => {
  const authError = await verifyAdminAuth(c)
  if (authError) return authError

  const name = c.req.param('name')
  if (!rollupNames.includes(name)) {
    return c.json({ error: `Unknown rollup. Use one of: ${rollupNames.join(', ')}` }, 400)
  }

  const row = await c.env.TELEMETRY_DB.prepare(`SELECT through, computed_at, body FROM usage_rollup WHERE name = ?`)
    .bind(name)
    .first<{ through: string; computed_at: string; body: string }>()
  if (!row) return c.json({ error: 'No run has finished yet' }, 404)

  const answer: RollupResponse<unknown> = {
    through: row.through,
    computedAt: row.computed_at,
    stale: isStale(row.through, new Date()),
    data: JSON.parse(row.body),
  }
  return c.json(answer)
})

/** Runs the rollup now, whatever is stored: the first fill, and the way back from a failed night. Takes about a minute. */
usageRollup.post('/admin/usage-rollup/run', async (c) => {
  const authError = await verifyAdminAuth(c)
  if (authError) return authError
  return c.json(await runUsageRollup(c.env.TELEMETRY_DB, new Date()))
})

export { usageRollup }
