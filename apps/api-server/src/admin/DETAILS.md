# Admin endpoints details

Pull-tier docs for `src/admin/`. Must-know invariants live in `CLAUDE.md`; the tables these queries read are documented
where they're written (`../telemetry/DETAILS.md`, `../licensing/DETAILS.md`), and the retention windows that shape them
in `../../DETAILS.md` § Data retention.

Read this before any non-trivial work here: editing, planning, reorganizing, or advising.

## Files

- **`admin.ts`**: `/admin/stats` (activation + device counts), `/admin/downloads` (by day/version/arch/country/source,
  raw `count` plus deduped `uniqueCount`), `POST /admin/downloads/forget-internal` (the one write here: deletes our own
  downloads from the hash window now, `../telemetry/DETAILS.md` § Download tracking), `/admin/active-users`,
  `/admin/update-activity` (per-day distinct update-enabled installs, the retained aggregate ∪ today's raw),
  `/admin/crashes` (by day/crash site/signal), `/admin/config-shape` (settings values per app version, § below),
  `/admin/feedback` (full text, reply-to email, `answeredAt`, and the linked logs' `errorReportId`, newest first;
  `answeredAt` is the cron's copy of the board card, `../../DETAILS.md` § Feedback replies), `/admin/error-reports`
  (per-bundle R2 metadata via `list` + custom metadata, newest first; `.amend.json` sidecars share the prefix and are
  skipped, since an amendment is part of its report rather than a second one).
- **`funnel.ts`**: `/admin/funnel`, its queries (`queryFunnelRows`), and the pure `buildDateList` / `shiftDate` /
  `parseDays` helpers. **`funnel-assemble.ts`**: the contract (`FunnelDay`, `CountryDay`), the row sets the queries
  return (`FunnelRows`), `normalizeCountry`, and the pure `assembleFunnel` (`funnel.ts` re-exports the public names).
  **`funnel-countries.ts`**: `/admin/funnel/countries` (`queryCountryRows` + the pure `assembleCountries`), reusing
  those helpers.
- **`feature-usage.ts`**: `/admin/feature-usage` and `featureUsageDefinitions`, the feature → event mapping (§ Feature
  usage). Tested by `feature-usage.test.ts` (real SQLite, the mapping's invariants, the route).
- **`usage-rollup.ts`**: the nightly rollup of the next-door two, its routes, and its cron jobs (§ Usage rollup).
- **`active-installs.ts`**: `/admin/active-installs`, its two queries, `compareVersions`, and the pure
  `assembleActiveInstalls` (§ Active installs). Tested by `active-installs.test.ts` (the pure rules, the SQL on real
  SQLite against a plain per-day `GROUP BY` and `/admin/funnel`, the route).
- Tests: `admin-stats.test.ts`, `admin-endpoints.test.ts`, `funnel.test.ts` (route auth/validation plus the pure date
  math, zero-fill, channel, D7/D28-knowability, retention-so-far, and `byCountry` rules), `funnel-sql.test.ts` (both
  funnels' SQL on real SQLite, seeded through the `/heartbeat` INSERTs, including the country slices summing to the
  day), `feedback-list.test.ts` (the feedback list through the app on real SQLite).

Consumer: the private SvelteKit dashboard in `apps/analytics-dashboard/`.

## DAU and app hours

What `/admin/active-installs`' per-day `dau` and `appHours` mean (§ Active installs).

- `dau`: `COUNT(DISTINCT anal_id)` that beat that day.
- `appHours`: `SUM(COALESCE(uptime_seconds, 3600)) / 3600.0` (`beatSecondsSql`, shared with § Active installs), how long
  the app ran that day summed over installs. A beat reports the runtime it accounts for; a beat from a client older than
  `uptime_seconds` stores NULL and counts as one hour, because those clients beat hourly. That's what lets rows from
  before and after the three-hour cadence join in one series. ❌ Don't go back to counting rows: a row count measures
  the beat cadence, so it drops by two thirds the day a release changes it, with no change in use.

The whole beat counts on the day it ARRIVED, so runtime that spans midnight lands on the later day. At a three-hour
cadence that shifts a little runtime across a day boundary and changes no weekly or monthly total.

## Feedback's `answeredAt`

The dashboard's "Awaiting reply" count is reply-to email AND `answeredAt` null. Nothing here writes it: the cron copies
it from the feedback's board card, up to three hours behind (`../../DETAILS.md` § Feedback replies). A hand toggle
(`PUT /admin/feedback/:id/answered`) existed and went unused, because David closes the card instead, so the count read
14 while the real number was zero; ❌ don't bring a second writer back, it would fight the sync.

## Auth

Every route here takes `Authorization: Bearer <ADMIN_API_TOKEN>` through `verifyAdminAuth` (`../admin-auth.ts`), which
rate-limits, compares with the timing-safe `constantTimeEqual`, and records a rejection (`../../DETAILS.md` § Admin
gate). `/admin/generate`, `/admin/revoke`, and `/admin/licenses` take the same token but live in `../licensing/`: they
mint, kill, and list licenses rather than aggregate telemetry, so they belong with the money code. The last is what the
dashboard's Licenses page calls (every ledger row with a computed state, plus activation codes in KV that no row
explains): `../licensing/DETAILS.md` § The licenses listing.

## Per-day funnel (`GET /admin/funnel`)

One admin endpoint the dashboard uses to render its top "Daily funnel" table in a single call, instead of stitching
per-metric endpoints together. Params: `?days=N` (default 30, an integer 1..400, else 400) and an optional `?country=CC`
(ISO-2, case-insensitive, else 400). Returns `FunnelDay[]`, oldest UTC day first, **including today** (a partial day).
Every column is bucketed by UTC day (`date()` in D1 is UTC; Listmonk timestamps are normalized to UTC here), so a "day"
means the same window across all columns. `null` (not 0) means "unknown", which the dashboard renders as a dash.

**The contract only grows.** Every field below stays; new ones are additive, and the dashboard tells an older Worker
apart by a field it lacks (an old Worker ignores `country` and answers the global rows, so the dashboard must not
present those as a country's).

**With `country`**, the download columns filter on `downloads.country` (the download's own request), while
`newInstalls*`, `dau`, and every retention field filter on the country of the install's first beat
(`install_summary.first_beat_country`, § Install summary; `dau` counts the beats of installs from that country).
`newsletterSignups` is `null` for every day: Listmonk has no country, and Listmonk isn't asked.

Per-day columns and how each is derived:

- `downloads` + `downloadsBySource` (`{ website, homebrew, other }`): `COUNT(*)` of `downloads` rows by
  `COALESCE(source, 'other')`. Bots already filtered at write time; rows before migration 0008 have NULL source →
  `other`.
- `downloadsByRef` (`Record<ref, count>`): the same rows grouped by `COALESCE(ref, '(none)')`, so the dashboard can
  attribute installs to a first-touch channel. NULL ref (Homebrew, direct links, return visits in a later session, and
  rows before migration 0009) buckets under `"(none)"`. An empty object means no downloads that day. The `ref` is
  already sanitized at write time, so the grouping is on the stored value as-is.
- `downloadsByReferer`: the same rows grouped by the stored `Referer` host, the breakdown that illuminates the large
  `(none)` `ref` bucket.
- `downloadsByOs` (`{ macos: n, windows: n, … }`, only OSes with downloads, summing to `downloads`): the file's OS, read
  off the same rows as the UA split (`queryDownloadsByUa` groups by `os` too), so it costs no query of its own. Every
  row before migration `0033` is `macos`. Also on each `CountryDay` (optional, like the other breakdowns).
- `downloadsByUaFamily` (`{ human, bot, unknown }`) + `humanInstalls`: per-row family via `resolveUaFamily`
  (`../user-agent.ts`), which prefers the stored `ua_family` and falls back to classifying the raw UA against the row's
  `os` for pre-`0013` rows. `humanInstalls = human + unknown`: it drops only the provably-impossible downloads and keeps
  every ambiguous one, so it never overclaims. The classification rules and why `human` is NOT a clean count:
  `../telemetry/DETAILS.md` § Download tracking.
- `newInstalls` + `newInstallsByChannel` (`{ homebrew, direct, unknown }`, summing to `newInstalls`): installs whose
  **first-ever** beat (`install_summary.first_beat_at`) fell on that UTC day, so an install that first beat months ago
  never counts as "new" inside the window. The channel is the install's first non-NULL `install_channel`; NULL (clients
  older than the field) and any value the server doesn't know land in `unknown`.
- `dau`: `COUNT(DISTINCT anal_id)` beating that day (true DAU, same definition as § DAU and app hours).
- `d7Retention` (0..1 fraction) + `d7Retained` (raw count): **D7 definition** — for a cohort whose first heartbeat was
  on day X, an install is "D7 retained" if it has ANY heartbeat in the half-open window `[X+7d, X+8d)` (exactly the 7th
  day after install). `d7Retained` is the distinct count of such installs; `d7Retention = d7Retained / newInstalls(X)`.
  Both are `null` for cohorts younger than 8 days (the window hasn't fully passed, so it's genuinely unknown, not 0). An
  old cohort with installs but no retained beats is `0`, not `null`.
- `retentionSoFar` (`{ day, retained } | null`): the dashboard's grey "tentative" D7 point. For a cohort 2–7 days old
  with installs, `day` is the latest fully passed day index n = age − 1 (1..6) and `retained` the cohort installs with a
  beat in `[X+n, X+n+1)`, the D7 definition with n in place of 7. `null` for younger cohorts, for D7-knowable ones, and
  for a day with no installs.
- `d28Retention` + `d28Retained` + `d28SoFar`: the same three with 28 in place of 7. D28 is known once the cohort is at
  least 29 days old; `d28SoFar` covers cohorts 8–28 days old (`day` 7..27), so it starts exactly where D7 becomes known.
  One pure helper (`horizonRetention`) derives both horizons.
- **How `queryRetention` reads it**: three windows per install, UNIONed: `[X+7, X+8)`, `[X+28, X+29)`, and yesterday. A
  cohort n+1 days old has fully passed day n exactly at yesterday, so that one window answers both "so far" fields for
  every cohort 2–28 days old, and each install's lookup touches about three days of beats rather than its first four
  weeks. The windows can overlap (yesterday is day seven for an eight-day-old cohort), hence `COUNT(DISTINCT)`. The
  offsets it returns are 7, 28, and age − 1, nothing else.
- `byCountry` (`Record<country, CountryDay>`): the day sliced per country, for the dashboard's instant country filter.
  Keys are ISO-2 or `"(unknown)"` (`normalizeCountry`), and a country with nothing that day is absent. `CountryDay` is
  `{ serverDownloads, humanInstalls, downloadsBySource, downloadsByRef?, downloadsByReferer?, downloadsByUaFamily?, newInstalls, newInstallsByChannel, d7Retained, d28Retained, retentionSoFar, d28SoFar }`,
  each with the top-level field's meaning and null rules; rates are left to the dashboard (sum the counts, then divide).
  The three download breakdowns are sparse to keep the response small (`byCountry` is most of it, about 1.1 MB at 181
  days with the slices alone, measured 2026-11-11): only non-zero entries (`downloadsByUaFamily` is `{ bot: 3 }`, not
  three keys), and absent on a slice with no downloads. A reader treats an absent breakdown as empty once any slice in
  the response carries one; a response where none does is an older Worker. A download counts under its own country, an
  install under its first beat's. **The slices sum to the day by construction**: the download (source, ref, referer,
  UA), install, and retention queries are grouped by country too, and `assembleFunnel` builds the day's own numbers by
  summing the slices (`funnel-sql.test.ts` asserts the invariant). That grouping is what keeps it at the same seven
  queries; ❌ never a query per country.
- `newsletterSignups`: Listmonk subscribers (newsletter list `LISTMONK_NEWSLETTER_LIST_ID`, default 3, **plus** beta
  list `LISTMONK_BETA_LIST_ID`) whose `created_at` falls on that UTC day, via one read-only
  `GET /api/subscribers?query=...` filtered by `created_at >= sinceDate`, paginated, then bucketed in code. Caveat:
  `created_at` is the subscriber's creation time, not the per-list join time, so someone who joins a second list later
  is counted only on their original signup day (fine for a coarse acquisition signal). Best-effort: when Listmonk is
  unconfigured (URL/user/token missing) OR the query throws, signups are `null` for every day, never 0 — so the
  dashboard distinguishes "no signups" from "couldn't ask". The list ids MUST be TOML integers in `[vars]` (the resolver
  checks `typeof === 'number'`); a string drops that list from the count.

`buildDateList` and `assembleFunnel` are pure and exported so the date math, zero-fill, and D7/D28-knowability logic are
unit-tested without a live D1 (`funnel.test.ts`); the SQL is proved on real SQLite by `funnel-sql.test.ts`, and can be
eyeballed against a local D1 with `../../scripts/seed-funnel-local.sql` (hand-computed expectations are in that file's
header). The upsert, `julianday` offsets, and the three-window UNION retention query ran clean on a local D1 (wrangler
4.151.0, a probe script, 2026-11-10); the remote D1 can't run them until migrations 0031 and 0032 are applied.

## Per-country funnel (`GET /admin/funnel/countries`)

`?days=N` (same bounds as `/admin/funnel`) and an optional `?end=YYYY-MM-DD` (inclusive, no later than today; a
malformed or future one is a 400): the N UTC days ending `end`, or ending today (partial) without it. That's how the
dashboard's back/forward steps reach a past window. The `X-Window: since..end` response header names the days answered;
an older worker ignores `end`, and the missing header is how the dashboard tells. Returns
`[{ country, serverDownloads, humanInstalls, newInstalls, d7Cohort, d7Retained, d28Cohort, d28Retained }]` over the
whole window:

- `serverDownloads` / `humanInstalls`: `downloads` rows by their own `country`, `humanInstalls` dropping the `bot`
  family exactly as `FunnelDay.humanInstalls` does.
- `newInstalls`: installs whose first beat fell in the window, by `install_summary.first_beat_country`.
- `d7Cohort` / `d7Retained`: of those, the installs in cohorts at least eight days old (first beat before today minus
  seven, and inside the window), and the ones among them retained at D7. The dashboard divides the two; a young cohort
  counts in `newInstalls` only.
- `d28Cohort` / `d28Retained`: the same for D28, cohorts at least 29 days old (first beat before today minus 28). One
  query reads both retention windows.
- `country` is ISO-2, or `"(unknown)"` for anything else: a NULL install country, and the `unknown` / `XX` / `T1` values
  `downloads.country` can hold (`normalizeCountry`).
- Sorted by `newInstalls`, then `serverDownloads`, both descending; on a full tie `(unknown)` goes last, then by code.

## Install summary

`install_summary` (migration `0031`) is one row per install: `anal_id`, `first_beat_at`, the install's first non-NULL
`country` and `install_channel`, and `first_beat_country` (migration `0032`), the country of the first beat itself.

**Decision: per-country install facts read `first_beat_country`, ❌ never `country`.** An install from before the field
gains a `country` on its next beat, but only installs still in use ever beat again, so a country built on `country`
counts its survivors and not its churned installs: its installs look lower and its retention higher than they are. The
first-beat country is either known at install time or never, so every install counts under a real country or
`"(unknown)"` regardless of whether it stuck around. `/heartbeat` writes it on the insert only; every install from
before `0032` backfills NULL (`"(unknown)"`), even one whose `country` filled in later. That's every per-country number
in `/admin/funnel` (`?country=`, `byCountry`) and `/admin/funnel/countries`; downloads keep `downloads.country`, which
has always been recorded with the request. `country` stays for whatever doesn't need the cohort to be honest.

**Decision: maintain it at ingest rather than aggregate at query time.** Why:

- D1 bills rows READ, and every per-install fact (first beat, country, channel) needs a `GROUP BY anal_id` over the
  whole `heartbeat` table, which is every beat ever (about eight a day per active install, kept two years). The funnel
  did that twice per load, the new columns would add more, and `/admin/funnel/countries` three. The summary is one row
  per install (a few hundred), with `first_beat_at` indexed.
- "First non-NULL" is awkward at query time (window functions or correlated subqueries per load) and trivial at write
  time.
- The write cost is one upsert per beat in the beat's own `batch`, so beat and summary commit together. Its `WHERE`
  makes the common case (nothing new to fill) a no-op rather than a row write.
- It also stays right where the beats don't: once retention deletes an install's two-year-old first beat, `MIN()` over
  `heartbeat` would move its "install day" forward, while `first_beat_at` keeps the real one.

Keeping it in step is three call sites: `/heartbeat` (`upsertInstallSummarySql`, `../telemetry/heartbeat.ts`), the
synthetic sweep (`deleteSyntheticInstallSummariesSql`, BEFORE the beats go, since the classifier reads `heartbeat`), and
the retention sweep (`deleteOrphanInstallSummariesSql`, AFTER the heartbeat delete). A SQL trigger would make it one,
but `CREATE TRIGGER` bodies are known to fail in D1 migrations (`workers-sdk` issue 4998, "incomplete input" on remote),
so the logic stays in code where tests reach it. A raw `INSERT INTO heartbeat` (a seed script, a test) leaves the
summary behind; build it with the migration's backfill `SELECT`. `/heartbeat` binds `created_at` explicitly, so the
summary's `first_beat_at` is the beat row's `created_at` to the second.

The retention join reads `idx_heartbeat_anal_created` (`anal_id, created_at`), so each cohort install's lookup touches
its first week of beats only; that index replaced `idx_heartbeat_anal`, whose every use it covers.

## Config shape (`GET /admin/config-shape`)

Two queries over one CTE that reduces the window to each install's LATEST heartbeat
(`ROW_NUMBER() OVER (PARTITION BY anal_id ORDER BY created_at DESC, id DESC)`), so an install that beat hourly for a
week weighs exactly as much as one that ran for an afternoon, and a setting changed mid-window reads at its current
value. `config_json IS NOT NULL` filters inside the CTE, keeping `json_each` off a NULL from a release that predates the
config shape.

- `installs`: `[{ appVersion, installs }]`, the per-version denominator.
- `values`: `[{ appVersion, key, type, value, installs }]`, one row per distinct value of each key.
- `fullDiskAccess`: `[{ appVersion, granted, installs }]`, the raw read of the `fdaGranted` runtime flag (not a setting,
  so the dashboard's manifest can't resolve it) over macOS installs only: off macOS the app reports true, with nothing
  to grant. Zero-install rows are dropped. Two `SUM`s folded into the `installs` query, so it costs no extra rows read.

`type` is SQLite's `json_each.type` (`true` / `false` / `integer` / `real` / `text`) and travels beside `value` because
D1 flattens a JSON boolean to `1` / `0`; the dashboard rebuilds the real type from the pair.

**Why `appVersion` can't be summed away.** The config shape is sparse (the app persists only settings a user explicitly
CHANGED), so a key absent from an install's row means "on the default" OR "the setting didn't exist in that build". Only
the per-version defaults manifest on the dashboard separates those, and it needs the version to do it. Collapsing
versions here would make every adoption number silently wrong for older installs.

## Feature usage (`GET /admin/feature-usage`)

`?range=7d|30d|90d` (default `30d`). Per feature (the repo-root `feature-status.json` ids), the distinct installs and
event count over the window, plus an optional breakdown, against the window's active installs. The per-release
feature-status review reads it through the dashboard's `/api/report` (§ "Feature usage" there).

- **The window.** Without `end`, it rolls back `range` days from now (today partial included), and the response is
  `{ range, since, activeInstalls, features }`, byte-identical for callers that never pass `end`. With `?end=YYYY-MM-DD`
  (inclusive, no later than today UTC; malformed or future is a 400, parsed by `parseEndDate` as on
  `/admin/funnel/countries`), it is the `range` complete UTC days ending `end`: `[end − days + 1 00:00, end + 1 00:00)`.
  The response then also carries `until` (the exclusive end, RFC 3339) and a per-feature `firstSeenAt`. An older Worker
  ignores `end`, and the missing `until` is how the dashboard tells.
- **`firstSeenAt`** is the earliest stored `occurred_at` among the feature's events, or `null` if none was ever stored.
  It's what keeps a previous-period change honest: a previous window that starts before the feature's events existed
  reads `0`, which isn't a real zero, so the dashboard prints `–` for that change. It's a lower bound for a
  prop-filtered match (`pane_navigated` predates `volume_kind=archive`), which is fine for that purpose. `seenEventsSql`
  answers both it and `everSeen`: a `MIN(occurred_at)` per event name with the event pinned, which reads the first entry
  of `idx_analytics_event_event_occurred` for it (about three rows per event on production, 2026-11-17, against two for
  the `EXISTS` probe it replaced).

- **The mapping is `featureUsageDefinitions` in `feature-usage.ts`, the one place it lives.** Each entry is a feature
  id, its name, the events that count (`{ event }`, or `{ event, prop, values }` for "only these property values", like
  `pane_navigated` with `volume_kind=archive`), and an optional `split` (`'event'`, or a property such as `outcome`). A
  new event is one line there; SQL, dashboard, and report follow. `feature-usage.test.ts` pins every id and name against
  `feature-status.json`, and that no two matches can claim the same stored event.
- **AI rename vs AI file organization** split the `suggestion_group_*` events on `verb`: `rename` is `ai-rename`, the
  other file verbs `ai-batch`; the server verbs belong to neither.
- **"Never stored" is not zero.** `everSeen` says whether any of the feature's events exists in the table at all
  (`seenEventsSql`, one indexed lookup per event name). The dashboard prints "no data yet" for `false`, so a mapping can
  land before the release that ships its event without reading as 0% adoption.
- **Denominator**: `COUNT(DISTINCT anal_id)` over `heartbeat` in the window, the `/admin/active-installs` population.
  Suppressed and tooling installs never send (`apps/desktop/src-tauri/src/analytics/DETAILS.md` § The suppression gate)
  and the synthetic sweep deletes the leftovers from both tables, so no query-side exclusion is needed, same as every
  other admin endpoint.
- **The window is on `occurred_at`** (the client's clock, RFC 3339), compared as a string against `Date.toISOString()`;
  the heartbeat side compares `created_at` in SQLite's `YYYY-MM-DD HH:MM:SS`. Both bounds go in each side's own format:
  `occurred_at >= '<start>T00:00:00.000Z' AND occurred_at < '<end+1>T00:00:00.000Z'`, and
  `created_at >= '<start> 00:00:00' AND created_at < '<end+1> 00:00:00'`.
- **Install ids never leave the Worker.** The query returns one row per (event, value, install); `toUsageRows` names
  each by feature and part, and `assembleFeatureUsage` folds them into counts before responding.

**Decision: a per-install `GROUP BY` on the raw event and its one property, mapped to features in TypeScript.** D1 runs
one query at a time and refuses every query, app traffic included, once a 10-second window costs too much, so this
query's CPU matters as much as its rows. With the mapping as SQL `CASE` arms, each event in the window was compared with
every mapped name twice: about 1,040 ms per 30-day window on production, the most expensive read of a dashboard load,
and twice the plain branch's time for the shape here on a local 300,000-event seed (164 ms against 84 ms, `node:sqlite`,
2027-01-01). On 2027-01-01 `/`, `/product`, and `/api/report` loaded within ten seconds on a cold cache, and D1 refused
ten admin queries over two seconds (answers in about 10 ms, none of it app traffic).

Each event has one `value`, the property its match filters on or its feature splits by; a mapping that needs two throws
(`eventValueProps`). Rows read stay one per wanted event in the window. Shapes that read more, production, 30d,
2026-11-11, ~120,000 mapped events: a join against a `VALUES` map 970,000 (the planner put the map outside and re-read
`pane_navigated` once per mapped volume kind), the event table forced outside with `CROSS JOIN` 6.6 million. Event names
are interpolated, not bound, because D1 caps a statement at 100 bound parameters; every token passes `assertSafeToken`
first. `seenEventsSql` takes its names as a `json_each` list because D1 rejects a `UNION ALL` of 30 probes ("too many
terms in compound SELECT", production, 2026-11-11), which plain SQLite accepts.

**Decision: `pane_navigated` reads through its own partial index on `volume_kind`.** `pane_navigated` is ~80% of the
mapped events and ~80% of it is `volume_kind=local`, which counts toward nothing. After usage roughly doubled in late
November, the 30d window read 360,866 rows (636,378 for 90d) and the dashboard report, which reads two windows beside
its other D1 sources, intermittently hit "D1 DB is overloaded. Too many resources consumed within a 10 second window" (a
500 on `/admin/feature-usage`, 2026-12-18, `wrangler tail`). So `featureUsageSql` is a `UNION ALL` of index ranges: the
plain events through `idx_analytics_event_event_occurred`, and each `propIndexes` event through its partial expression
index (`0036_pane_navigated_volume_kind_index.sql`) on only the kinds the mapping counts, named with `INDEXED BY` so a
planner change errors instead of silently reading every local navigation again. Each branch groups on its own: D1 also
bills each row that goes through the `GROUP BY` sorter, and a shared `GROUP BY` over the union would add a co-routine
pass. A feature mapping both an indexed and a plain event gets one row per branch for an install, which
`assembleFeatureUsage` folds. The index's expression must stay byte-identical to `jsonPropSql`'s `json_extract`, or
`INDEXED BY` fails; `feature-usage.test.ts` checks the plan against the real migrations.

## Active installs (`GET /admin/active-installs`)

`?days=N` (an integer 1..400, default 181, else 400; `parseDays`). Returns `{ days, windows }`, both built from the
heartbeat population (§ DAU and app hours). Install ids are folded into counts in `assembleActiveInstalls` and never
leave the Worker.

- `days`: `ActiveInstallsDay[]`, the last N UTC days oldest first, **today (partial) included**, a day with no beats
  zero-filled. Per day: `dau` (distinct installs that beat), `newInstalls` (first-ever beat that day, from
  `install_summary.first_beat_at`, so it equals `/admin/funnel`'s), `appHours` (`beatSecondsSql`;
  `active-installs.test.ts` checks both against a plain per-day `GROUP BY`), `wau` / `mau` (distinct installs with a
  beat in [day − 6, day] / [day − 27, day]), and `byVersion` (installs by the version they ran that day; an install on
  two versions counts under the higher, so the values sum to `dau`), and `byOs` (installs by OS, also summing to `dau`:
  the beat's `os`, or for a beat from a client older than the field, what its `os_version` says, through `osOfRow` in
  `../client-os.ts`).
- `windows`: `VersionWindow[]` for 7, 30, and 90 days, each `{ days, since, until, installs, byVersion }` over complete
  days ending yesterday (`since` = today − days, `until` = yesterday, both inclusive). Here `byVersion[v]` counts the
  installs with ANY beat on `v` in the window, the "installs exposed to v" denominator an errors-per-100 rate needs, so
  an install that upgraded counts under both and the values can sum past `installs`.
- **WAU and MAU** come from per-install interval coverage: each beat day `a` covers `[a, a + 6]` (or `+ 27`),
  overlapping intervals merge per install, each is clipped to the output range (a beat yesterday covers today, never a
  day past it), and a +1/−1 difference array sums them. The beat query reads back to `min(first day − 27, today − 90)`
  (`readSinceFor`), so the first day's MAU and the 90-day window are whole even when N is short.
- **Version order is `compareVersions`**: numeric per dot-separated part; a part that isn't all digits (`0-beta` in
  `0.62.0-beta.1`) sorts below any number, so a pre-release sits below its release; then a string compare, so it's a
  total order. ❌ Never SQL `MAX(app_version)` (string order puts `0.9.0` above `0.10.0`). The dashboard mirrors it in
  `apps/analytics-dashboard/src/lib/versions.ts`; change both together.
- **Synthetic installs**: the synthetic sweep deletes an install's beats only after seven quiet days (`../../DETAILS.md`
  § Synthetic heartbeats), so the last week's `dau` and `wau` can still hold installs that later vanish, the same as
  every other heartbeat count. Not corrected here; the dashboard notes it.

**Decision: one row per beat, folded in TypeScript, ❌ no SQL `GROUP BY`.** D1 bills the grouping's sorter as rows read.
Measured with `wrangler d1 execute --remote` on production, 2026-11-17, window from 2026-04-24 (a 181-day response):
`GROUP BY date, anal_id, app_version` returned 12,574 rows but read 132,126 for 66,063 beats in 537 ms; the raw per-beat
select reads 66,063 (each beat once) in 199 ms and returns 66,063 rows. The same split showed locally under
`wrangler dev` (wrangler 4.151.0) on a 160,009-beat seed: 320,018 grouped vs 160,009 raw. The new-installs query reads
`install_summary` (2,110 rows read on production for 1,055 installs in the window), not `heartbeat`.

## Usage rollup

`usage-rollup.ts` computes what the dashboard shows of § Feature usage and § Active installs once a night, into
`usage_rollup` (migration `0039`), because those were the two heavy reads of a cold page load. Four rows, each one
answer as JSON, replaced whole: `active-installs` (the 181-day answer without today's partial day) and
`feature-usage-7d`, `-30d`, `-90d` (`{ current, previous }`, each a `?range=&end=` answer).

- **Serving**: `GET /admin/usage-rollup/:name` answers `{ through, computedAt, stale, data }`, one row read. `through`
  is the last complete UTC day counted. 404 means no run has finished yet. The live endpoints stay, for other windows
  and for checking the rollup against; ❌ no page may load them.
- **When**: its own trigger, 03:45 UTC (`ROLLUP_CRON`), with 06:45 and 09:45 as retries that do nothing once the night
  is in. Its own invocation, so it never shares the 1,000 ms CPU limit with the daily jobs. 03:45 is after the daily
  sweeps and gives the evening's three-hour heartbeats time to bring the day's last events.
- **By hand**: `POST /admin/usage-rollup/run` recomputes now, whatever is stored (about a minute). For the first fill,
  or after fixing what broke a night. Off-peak, and ❌ not in a loop. One before 03:45 UTC doesn't stand in for the
  night's own run, since the evening's last events are still on their way.
- **Paced**: one query at a time (at most 10 days of events or 15 of beats), a second's pause after each, stopping at
  the first error or past 5 million rows read. D1 refuses everybody's queries once a 10-second window costs too much.
- **A new mapped feature, or a changed shape, shows after the next run.**

**Decision: recompute everything every night, ❌ no incremental daily rows.** Distinct installs over 7, 30, or 90 days
can't be added up from daily counts, and keeping ids per day to do it would copy the install ids into a second table.
Recomputing also makes the hard cases disappear:

- **Late events** (a laptop offline for a week sends its `occurred_at` days later) are in the next night's numbers,
  however old, so a day's count can still grow for a while. The same held for the live query.
- **Missed nights** need no catch-up: one run fills everything.
- **Swept installs** (§ Synthetic heartbeats) and expired rows leave the numbers with the next run.

**When it fails**, the old rows stay and say which day they end on. The job alerts at once like any daily job
(`../../DETAILS.md` § Cron alarms). "Usage rollup freshness", on the 12:00 UTC tick, alerts when last night's numbers
still aren't there, which catches what the job can't report: a trigger that never fired, or a run stopped at the CPU
limit. From 04:00 UTC on, `stale` is true for numbers that don't reach yesterday, and the dashboard shows a warning.

**How it stays equal to the live answers**: the same fold (`assembleActiveInstalls`, `assembleFeatureUsage`), fed in
spans whose edges are every window's edges. `usage-rollup.test.ts` compares every field against the live queries on
seeded random histories. Beats come grouped per day, install, version, and OS (`activeInstallDaysSql`), which bills
about twice the rows of the raw read but parses several times fewer, so the run stays far under the CPU limit.

## Rollup-versus-live union

Two endpoints read a summary table that the retention sweep or the daily cron fills, unioned with live rows for the days
the summary doesn't cover yet:

- `/admin/downloads` prefers `downloads_daily_unique` (migration `0014`, written by the retention sweep BEFORE it clears
  `hashed_ip`; keyed by `os` too since `0033`, so a Mac and a Windows `x86_64` count of one day never merge) and falls
  back to `COUNT(DISTINCT hashed_ip)` over live rows inside the 90-day window.
- `/admin/update-activity` prefers `daily_active_users` (written by the daily aggregation job) and falls back to raw
  `update_checks` for the seven days before pruning.

Query only the live table and every day past its window silently reads as zero, with no way back. The ordering guarantee
that makes this work (roll up before clearing, cutoffs snapped to midnight UTC) is in `../../DETAILS.md` § Data
retention.
