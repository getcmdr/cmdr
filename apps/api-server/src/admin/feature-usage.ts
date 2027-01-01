import { Hono } from 'hono'
import { verifyAdminAuth } from '../admin-auth'
import type { Bindings } from '../types'
import { shiftDate } from './funnel'
import { parseEndDate } from './funnel-countries'

/**
 * `/admin/feature-usage?range=7d|30d|90d[&end=YYYY-MM-DD]`: per feature (the ids in the repo-root
 * `feature-status.json`), how many installs used it in the window and how many events it produced,
 * against the window's active installs. Without `end` the window rolls back from now; with it, it's
 * the complete UTC days ending `end`. The per-release feature-status review reads it through the
 * dashboard's report. `DETAILS.md` § Feature usage.
 */

const featureUsage = new Hono<{ Bindings: Bindings }>()

/** One event that counts toward a feature, optionally only when a property holds one of `values`. */
export interface FeatureEventMatch {
  event: string
  prop?: string
  values?: readonly string[]
}

export interface FeatureUsageDefinition {
  /** A `feature-status.json` id. `feature-usage.test.ts` pins it, and `name`, against that file. */
  id: string
  name: string
  matches: readonly FeatureEventMatch[]
  /**
   * An optional breakdown of the feature's events: `'event'` splits by event name, any other value by
   * that property (`outcome`, say). Each part counts its own installs and events.
   */
  split?: string
}

/** `pane_navigated` into one of these volume kinds (`VolumeKind` in the desktop app). */
function navigated(...kinds: string[]): FeatureEventMatch {
  return { event: 'pane_navigated', prop: 'volume_kind', values: kinds }
}

const suggestionEvents = ['suggestion_group_proposed', 'suggestion_group_approved', 'suggestion_group_rejected']

function suggestions(...verbs: string[]): FeatureEventMatch[] {
  return suggestionEvents.map((event) => ({ event, prop: 'verb', values: verbs }))
}

/**
 * THE feature → event mapping. A new event is one line here; the SQL, the dashboard, and the report
 * follow. Event names and props are the catalog's (`apps/desktop/src-tauri/src/analytics/DETAILS.md` §
 * Starter event set). An event the app has never sent reads as "no data yet" on the dashboard, so a
 * mapping can land before the release that ships its event.
 *
 * - `ai-rename` vs `ai-batch` split the `suggestion_group_*` events on `verb` (`ProposalVerb`): `rename`
 *   is AI rename, the other file verbs are AI file organization. The server verbs (`add_server`,
 *   `edit_server`) belong to neither.
 */
export const featureUsageDefinitions: readonly FeatureUsageDefinition[] = [
  { id: 'search', name: 'Search', matches: [{ event: 'search_used' }], split: 'mode' },
  { id: 'select-files', name: 'Select files dialog', matches: [{ event: 'select_files_used' }], split: 'mode' },
  { id: 'image-search', name: 'Image search', matches: [{ event: 'image_search_used' }] },
  {
    id: 'archives',
    name: 'Archives',
    matches: [navigated('archive'), { event: 'archive_edit_completed' }],
    split: 'event',
  },
  {
    id: 'operation-log',
    name: 'Operation log',
    matches: [{ event: 'operation_log_opened' }, { event: 'operation_rollback_run' }],
    split: 'event',
  },
  { id: 'multi-rename', name: 'Multi-rename tool', matches: [{ event: 'multi_rename_applied' }] },
  { id: 'ask-cmdr', name: 'Ask Cmdr', matches: [{ event: 'ask_cmdr_turn' }], split: 'outcome' },
  {
    id: 'network-drives',
    name: 'Network drives (SMB)',
    matches: [{ event: 'smb_connected' }, navigated('smb')],
    split: 'event',
  },
  {
    id: 'android-devices',
    name: 'Android devices (MTP)',
    matches: [{ event: 'mtp_connected' }, navigated('mtp')],
    split: 'event',
  },
  {
    id: 'android-adb',
    name: 'Android devices (ADB)',
    matches: [{ event: 'adb_connected' }, navigated('adb')],
    split: 'event',
  },
  { id: 'sftp', name: 'SFTP servers', matches: [{ event: 'sftp_connected' }, navigated('sftp')], split: 'event' },
  {
    id: 'webdav',
    name: 'WebDAV servers',
    matches: [{ event: 'webdav_connected' }, navigated('webdav')],
    split: 'event',
  },
  { id: 'nfs', name: 'NFS shares', matches: [{ event: 'nfs_connected' }, navigated('nfs')], split: 'event' },
  { id: 's3', name: 'S3 storage', matches: [{ event: 's3_connected' }, navigated('s3')], split: 'event' },
  { id: 'restic-backups', name: 'Restic backups', matches: [navigated('restic')] },
  { id: 'git-browser', name: 'Git browser', matches: [navigated('git-portal')] },
  { id: 'download-notifications', name: 'Download notifications', matches: [{ event: 'download_jump_used' }] },
  { id: 'go-to-path', name: 'Go to folder', matches: [{ event: 'go_to_folder_used' }] },
  {
    id: 'file-operations',
    name: 'File operations',
    matches: [{ event: 'file_transfer_completed' }, { event: 'delete_used' }],
    split: 'event',
  },
  { id: 'file-viewer', name: 'File viewer', matches: [{ event: 'viewer_opened' }], split: 'content' },
  { id: 'tabs', name: 'Tabs', matches: [{ event: 'tab_opened' }] },
  {
    id: 'drag-and-drop',
    name: 'Drag and drop',
    matches: [{ event: 'drop_received' }, { event: 'drag_out_completed' }],
    split: 'event',
  },
  { id: 'ai-tell-me', name: 'Tell me about this', matches: [{ event: 'tell_me_about_used' }], split: 'verdict' },
  { id: 'ai-rename', name: 'AI rename', matches: suggestions('rename'), split: 'event' },
  {
    id: 'ai-batch',
    name: 'AI file organization',
    matches: suggestions('move', 'copy', 'trash', 'delete', 'compress', 'extract'),
    split: 'event',
  },
]

/** Every token interpolated into the SQL below must look like this; `assertSafeToken` enforces it. */
const safeToken = /^[a-z0-9_$-]{1,100}$/

function assertSafeToken(token: string): string {
  if (!safeToken.test(token)) throw new Error(`feature-usage: unsafe SQL token ${JSON.stringify(token)}`)
  return token
}

function quoted(token: string): string {
  return `'${assertSafeToken(token)}'`
}

/** The distinct event names the mapping reads, in first-seen order. */
export function mappedEvents(definitions: readonly FeatureUsageDefinition[]): string[] {
  return [...new Set(definitions.flatMap((def) => def.matches.map((m) => m.event)))]
}

/** A property of the event row, as text (D1 hands a JSON `true` back as `1`; text compares stay exact). */
function propSql(prop: string): string {
  return `CAST(json_extract(e.properties_json, '$.${assertSafeToken(prop)}') AS TEXT)`
}

/** `pane_navigated`'s partial index on `(volume_kind, occurred_at)`, migration `0036`. */
export const paneNavigatedVolumeKindIndex = 'idx_analytics_event_pane_navigated_volume_kind'

/**
 * An event whose prop-filtered matches read through their own partial expression index on that prop, so
 * the rows no match wants are never read. The index's expression must be byte-identical to `jsonPropSql`.
 */
interface PropIndex {
  event: string
  prop: string
  index: string
}

const propIndexes: readonly PropIndex[] = [
  { event: 'pane_navigated', prop: 'volume_kind', index: paneNavigatedVolumeKindIndex },
]

/** The raw `json_extract`, as the expression indexes spell it (no CAST, so the index applies). */
function jsonPropSql(prop: string): string {
  return `json_extract(e.properties_json, '$.${assertSafeToken(prop)}')`
}

/**
 * An indexed event's branch: the values its matches want, or null when some match reads the event
 * without filtering on the indexed prop (then the event goes through the plain event index).
 */
function indexedValues(definitions: readonly FeatureUsageDefinition[], propIndex: PropIndex): string[] | null {
  const matches = definitions.flatMap((def) => def.matches).filter((m) => m.event === propIndex.event)
  if (matches.length === 0) return null
  const values: string[] = []
  for (const m of matches) {
    if (m.prop !== propIndex.prop || m.values === undefined) return null
    values.push(...m.values)
  }
  return [...new Set(values)]
}

/**
 * One row per (event, value, install) in the window, with that install's event count, where `value` is the
 * one property the mapping reads off that event (`eventValueProps`); `toUsageRows` turns them into
 * features. `?1` is the window start as an RFC 3339 UTC string, the shape `occurred_at` is stored in, so
 * the window is a range on an `(…, occurred_at)` index. `bounded` adds the exclusive end, `?2`, in the
 * same shape.
 *
 * It's a `UNION ALL` of index ranges, each grouped on its own (`branchSql`): the plain events through
 * `idx_analytics_event_event_occurred`, and each `propIndexes` event (`pane_navigated`) through its own
 * partial index, `INDEXED BY` so a planner change fails loudly instead of quietly reading every local
 * navigation again (~80% of the mapped rows; 264,000 rows per 30-day window on production, 2026-12-18,
 * which with the report's other reads tipped D1 into "DB is overloaded").
 *
 * ❌ Keep the feature mapping out of the SQL. As `CASE` arms it compared every event in the window with
 * every mapped name, twice, which was about half the query's CPU, and D1 refuses ALL queries, app traffic
 * included, once a 10-second window costs too much. A join against a `VALUES` map is worse still (970,000
 * rows read, production, 2026-11-11). This shape reads each wanted event in the window once.
 * `DETAILS.md` § Feature usage.
 */
export function featureUsageSql(definitions: readonly FeatureUsageDefinition[], bounded = false): string {
  const range = `e.occurred_at >= ?1${bounded ? ' AND e.occurred_at < ?2' : ''}`
  const indexed = propIndexes.flatMap((propIndex) => {
    const values = indexedValues(definitions, propIndex)
    return values === null ? [] : [{ propIndex, values }]
  })
  const indexedEvents = new Set(indexed.map(({ propIndex }) => propIndex.event))
  const plainEvents = mappedEvents(definitions).filter((event) => !indexedEvents.has(event))

  const branches = [
    ...(plainEvents.length === 0
      ? []
      : [
          branchSql(
            definitions,
            plainEvents,
            'analytics_event e',
            `e.event IN (${plainEvents.map(quoted).join(', ')}) AND ${range}`,
          ),
        ]),
    ...indexed.map(({ propIndex, values }) =>
      branchSql(
        definitions,
        [propIndex.event],
        `analytics_event e INDEXED BY ${assertSafeToken(propIndex.index)}`,
        `e.event = ${quoted(propIndex.event)} AND ${jsonPropSql(propIndex.prop)} IN (${values.map(quoted).join(', ')}) AND ${range}`,
      ),
    ),
  ]
  return branches.join('\nUNION ALL\n')
}

/**
 * One branch: its own events over one index range, grouped per (event, value, install). Each branch
 * aggregates on its own because a `UNION ALL` under a shared `GROUP BY` runs as a co-routine whose every
 * row D1 bills a second time. Branches read disjoint events, so no group repeats across them.
 */
function branchSql(
  definitions: readonly FeatureUsageDefinition[],
  events: readonly string[],
  from: string,
  where: string,
): string {
  return `SELECT e.event AS event, ${valueSql(definitions, events)} AS value, e.anal_id AS installId, COUNT(*) AS events
  FROM ${from}
 WHERE ${where}
 GROUP BY 1, 2, 3`
}

/** The `value` column: each event's one property, or NULL for an event whose mapping reads none. */
function valueSql(definitions: readonly FeatureUsageDefinition[], events: readonly string[]): string {
  const props = eventValueProps(definitions)
  const arms = events.flatMap((event) => {
    const prop = props.get(event)
    return prop === undefined ? [] : [`WHEN ${quoted(event)} THEN ${propSql(prop)}`]
  })
  return arms.length === 0 ? 'NULL' : `CASE e.event ${arms.join(' ')} END`
}

/**
 * The property the mapping reads off each event: the one its matches filter on, or the one its feature
 * splits by. One per event, since the query has one `value` column; a mapping that needs two throws.
 */
function eventValueProps(definitions: readonly FeatureUsageDefinition[]): Map<string, string> {
  const props = new Map<string, string>()
  for (const def of definitions) {
    for (const match of def.matches) {
      for (const prop of [match.prop, def.split === 'event' ? undefined : def.split]) {
        if (prop === undefined) continue
        const known = props.get(match.event)
        if (known !== undefined && known !== prop) {
          throw new Error(`feature-usage: ${match.event} needs both ${known} and ${prop}, but the query reads one`)
        }
        props.set(match.event, prop)
      }
    }
  }
  return props
}

/**
 * Names each (event, value, install) group by feature and part, dropping the groups no feature maps. A
 * group takes the FIRST match, so one stored event counts toward one feature at most;
 * `feature-usage.test.ts` pins that no two matches overlap.
 */
export function toUsageRows(definitions: readonly FeatureUsageDefinition[], rows: readonly EventRow[]): UsageRow[] {
  return rows.flatMap(({ event, value, installId, events }) => {
    const def = definitions.find((d) =>
      d.matches.some(
        (m) => m.event === event && (m.values === undefined || (value !== null && m.values.includes(value))),
      ),
    )
    if (def === undefined) return []
    return [{ feature: def.id, part: partOf(def, event, value), installId, events }]
  })
}

function partOf(def: FeatureUsageDefinition, event: string, value: string | null): string | null {
  if (def.split === undefined) return null
  return def.split === 'event' ? event : (value ?? '(none)')
}

/**
 * Which of the mapped events have EVER been stored, and the earliest `occurred_at` of each: one indexed
 * lookup per event (`MIN` over `idx_analytics_event_event_occurred` with the event pinned reads the
 * index's first entry for it, so this reads about one row per event however big the table is). It's
 * what lets the dashboard print "no data yet" for an event no release has shipped instead of a 0% that
 * reads as "nobody uses it", and `–` for a change against a previous window from before the event existed.
 *
 * The names come in as a `json_each` list because D1 refuses a `UNION ALL` of one probe per event ("too
 * many terms in compound SELECT", production, 2026-11-11), which plain SQLite runs fine.
 */
export function seenEventsSql(definitions: readonly FeatureUsageDefinition[]): string {
  const names = mappedEvents(definitions).map((event) => `"${assertSafeToken(event)}"`)
  return `SELECT event, firstSeenAt
  FROM (
    SELECT ev.value AS event, (SELECT MIN(occurred_at) FROM analytics_event WHERE event = ev.value) AS firstSeenAt
      FROM json_each('[${names.join(',')}]') ev
  )
 WHERE firstSeenAt IS NOT NULL`
}

/**
 * The denominator: installs that beat at least once in the window (`?1` on, before `?2` when
 * `bounded`, both SQLite's `YYYY-MM-DD HH:MM:SS`). Same population as `/admin/active-installs` (a
 * suppressed or tooling install never beats, and the synthetic sweep removes the rest), so a feature's
 * share reads against the Active use numbers.
 */
export function activeInstallsSql(bounded = false): string {
  const end = bounded ? ' AND created_at < ?2' : ''
  return `SELECT COUNT(DISTINCT anal_id) AS installs FROM heartbeat WHERE created_at >= ?1${end}`
}

export interface FeatureUsagePart {
  /** The event name for an `'event'` split, else the property's value (`(none)` when absent). */
  key: string
  installs: number
  events: number
}

export interface FeatureUsage {
  id: string
  name: string
  /** The mapping in words, like `pane_navigated[volume_kind=archive]`, so a reader can audit it. */
  sources: string[]
  /** Distinct installs with at least one matching event in the window. */
  installs: number
  events: number
  /** Whether any of the feature's events has ever been stored. `false` means "no data yet", not zero. */
  everSeen: boolean
  /**
   * On a bounded (`?end=`) window only: the earliest stored `occurred_at` among the feature's events,
   * RFC 3339, or null when none was ever stored. A lower bound for a prop-filtered match
   * (`pane_navigated` predates `volume_kind=archive`). A previous window starting before it reads a
   * zero that only means "not stored yet".
   */
  firstSeenAt?: string | null
  /** The `split` breakdown, biggest first; empty when the feature has no split. */
  parts: FeatureUsagePart[]
}

export interface FeatureUsageResponse {
  range: string
  /** The window start, RFC 3339 UTC. */
  since: string
  /** On a bounded (`?end=`) window only: the exclusive window end, RFC 3339 UTC (midnight after `end`). */
  until?: string
  /** Installs that beat in the window: every share's denominator. */
  activeInstalls: number
  /** In mapping order. */
  features: FeatureUsage[]
}

/** One (event, value, install) group of `featureUsageSql`. */
export interface EventRow {
  event: string
  value: string | null
  installId: string
  events: number
}

/**
 * One group named by feature (`toUsageRows`). The same (feature, part, install) can come more than once,
 * from several events or values. `part` is null for an unsplit feature.
 */
export interface UsageRow {
  feature: string
  part: string | null
  installId: string
  events: number
}

function describeMatch(match: FeatureEventMatch): string {
  if (match.prop === undefined || match.values === undefined) return match.event
  return `${match.event}[${match.prop}=${match.values.join('|')}]`
}

/** Distinct installs and summed events over some rows. */
function tally(rows: UsageRow[]): { installs: number; events: number } {
  return { installs: new Set(rows.map((row) => row.installId)).size, events: rows.reduce((s, r) => s + r.events, 0) }
}

/** The earliest of some RFC 3339 UTC strings (they sort as text), or null for none. */
function earliest(times: Array<string | undefined>): string | null {
  return times.filter((t) => t !== undefined).sort()[0] ?? null
}

/**
 * Folds the per-install rows into one entry per definition, zero-filled, in mapping order. `firstSeen`
 * maps each stored event to its earliest `occurred_at`; `withFirstSeen` puts that on each feature.
 */
export function assembleFeatureUsage(
  definitions: readonly FeatureUsageDefinition[],
  rows: UsageRow[],
  firstSeen: ReadonlyMap<string, string>,
  withFirstSeen = false,
): FeatureUsage[] {
  return definitions.map((def) => {
    const own = rows.filter((row) => row.feature === def.id)
    const byPart = new Map<string, UsageRow[]>()
    for (const row of own) {
      if (row.part === null) continue
      const partRows = byPart.get(row.part)
      if (partRows) partRows.push(row)
      else byPart.set(row.part, [row])
    }
    const parts = [...byPart.entries()]
      .map(([key, partRows]) => ({ key, ...tally(partRows) }))
      .sort((a, b) => b.events - a.events || a.key.localeCompare(b.key))
    return {
      id: def.id,
      name: def.name,
      sources: def.matches.map(describeMatch),
      ...tally(own),
      everSeen: def.matches.some((m) => firstSeen.has(m.event)),
      ...(withFirstSeen ? { firstSeenAt: earliest(def.matches.map((m) => firstSeen.get(m.event))) } : {}),
      parts,
    }
  })
}

const rangeDays: Partial<Record<string, number>> = { '7d': 7, '30d': 30, '90d': 90 }

/** A feature-usage window: from `since` on, and before `until` when bounded. */
export interface FeatureUsageWindow {
  since: Date
  until?: Date
}

/** `heartbeat.created_at` is SQLite's `YYYY-MM-DD HH:MM:SS`, not RFC 3339. */
function sqliteTime(time: Date): string {
  return time.toISOString().slice(0, 19).replace('T', ' ')
}

/**
 * Runs the three queries for a window. A bounded one (`until` set) also stamps each feature's
 * `firstSeenAt`; an open-ended one answers exactly as before `?end=` existed.
 */
export async function queryFeatureUsage(
  db: D1Database,
  window: FeatureUsageWindow,
  definitions: readonly FeatureUsageDefinition[] = featureUsageDefinitions,
): Promise<{ activeInstalls: number; features: FeatureUsage[] }> {
  const { since, until } = window
  const bounded = until !== undefined
  const isoBounds = bounded ? [since.toISOString(), until.toISOString()] : [since.toISOString()]
  const sqliteBounds = bounded ? [sqliteTime(since), sqliteTime(until)] : [sqliteTime(since)]
  const [usage, seen, active] = await Promise.all([
    db
      .prepare(featureUsageSql(definitions, bounded))
      .bind(...isoBounds)
      .all<EventRow>(),
    db.prepare(seenEventsSql(definitions)).all<{ event: string; firstSeenAt: string }>(),
    db
      .prepare(activeInstallsSql(bounded))
      .bind(...sqliteBounds)
      .first<{ installs: number }>(),
  ])
  const firstSeen = new Map(seen.results.map((row) => [row.event, row.firstSeenAt]))
  return {
    activeInstalls: active?.installs ?? 0,
    features: assembleFeatureUsage(definitions, toUsageRows(definitions, usage.results), firstSeen, bounded),
  }
}

featureUsage.get('/admin/feature-usage', async (c) => {
  const authError = await verifyAdminAuth(c)
  if (authError) return authError

  const range = c.req.query('range') ?? '30d'
  const days = rangeDays[range]
  if (days === undefined) return c.json({ error: 'Invalid range. Use 7d, 30d, or 90d' }, 400)

  const now = new Date()
  const end = parseEndDate(c.req.query('end'), now.toISOString().slice(0, 10))
  if (end === null) return c.json({ error: 'Invalid end. Use a YYYY-MM-DD day no later than today (UTC)' }, 400)

  if (end === undefined) {
    const since = new Date(now.getTime() - days * 86_400_000)
    const result = await queryFeatureUsage(c.env.TELEMETRY_DB, { since })
    const body: FeatureUsageResponse = { range, since: since.toISOString(), ...result }
    return c.json(body)
  }

  // The `days` complete UTC days ending `end` (inclusive): [end − days + 1, end + 1).
  const since = new Date(`${shiftDate(end, -(days - 1))}T00:00:00.000Z`)
  const until = new Date(`${shiftDate(end, 1)}T00:00:00.000Z`)
  const result = await queryFeatureUsage(c.env.TELEMETRY_DB, { since, until })
  const body: FeatureUsageResponse = { range, since: since.toISOString(), until: until.toISOString(), ...result }
  return c.json(body)
})

export { featureUsage }
