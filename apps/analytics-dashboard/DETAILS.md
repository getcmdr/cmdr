# Analytics dashboard — details

Read this before any non-trivial work here: editing, planning, reorganizing, or advising. `CLAUDE.md` is the
always-loaded summary; this is the depth.

## Stack

SvelteKit with `@sveltejs/adapter-cloudflare` (9+, Workers static assets; the adapter dropped Pages), Tailwind v4
(CSS-first in `src/app.css`, dark mode only), uPlot for the `/` timeline charts (`Chart.svelte`, `MiniTimeline.svelte`),
and plain SVG for `DailyChart.svelte`. All API keys stay server-side, behind `+server.ts` / `+page.server.ts`.
`pnpm check dashboard` runs all nine checks (§ Tooling).

## Multi-page structure

The dashboard is four routes under one shared layout. Each section is its own component; the route files just compose
sections and pass their loaded data down.

### Routes and sections

- `/` — Acquisition (`routes/+page.svelte`), in render order:
  - Acquisition trends (`components/sections/AcquisitionTrendsSection.svelte`): country chips (filtering in the browser)
    and one `TrendRow` per funnel metric (chart left, `StatsGrid` right), plus a row of three download breakdown pies
    under the clicks chart. The charts' and pies' window follows the picker. § "Acquisition trends".
  - By country, last N days (`components/sections/CountryFunnelSection.svelte`): the world map and the country table. §
    "The country map and table".
  - Awareness (`components/sections/AwarenessSection.svelte`), full page width: total page views, then one 1/3 card per
    site (getcmdr.com, getprvw.com, veszelovszki.com; one column below `md`), each with the site's page views and change
    beside its name and a `DonutChart` of its top referrers, then GitHub stars. § "Awareness referrer pies".
  - Interest (`components/sections/InterestSection.svelte`) and Download (`components/sections/DownloadSection.svelte`,
    with `CountryTable.svelte` and the per-day pie tooltip), side by side from `md`.
- `/product` — Product (`routes/product/+page.svelte`):
  - Full width first: `NeedsYouStrip` (messages awaiting a reply, error reports since the latest release, each linking
    to `#inbox`; renders nothing when both are zero) and `ProductHeadline` (seven `StatTile`s on yesterday: WAU, MAU,
    stickiness, hours per active day, D7, paying share, analytics on; math in `#lib/product-stats.ts`).
  - Then a grid, in this order: `UsageTrendsSection` (daily actives stacked new/returning with the update-check reach as
    `DailyChart`'s dotted `overlay`, and hours per active install), `RetentionCohortsSection` (the D7/D28 cohort rows;
    `/` keeps only its per-country D7/D28), `MoneySection` (`#lib/money.ts`), `OnboardingFunnelSection` (the state
    flags' reach over the installs whose build has each flag; `#lib/onboarding-funnel.ts`), `ReleaseRolloutSection`
    (yesterday's share on the latest release, over a daily stack by version; `#lib/rollout.ts`, § Color coding),
    `FeatureUsageSection`, `FeedbackErrorsSection` (`id="inbox"`, errors per 100 installs by version; the feedback list
    and the recent error reports sit behind closed-by-default `<details>`), and `SettingsAdoptionSection` (preferences
    only, 15 most-moved, the rest behind "Show all"). Layout: § "Product page layout". What the numbers mean: § "Product
    page".
  - No `SectionDescription`/`Methodology` blurbs on `/product`: the caveats live in (i) popovers.
  - `TrendRow` glue both pages share (stats per window, daily and rolling rates, `viewRange`, `cell`):
    `#lib/trend-row.ts`.
- `/links` — Link codes (`routes/links/+page.{svelte,server.ts}`): CRUD for the `?r=` short codes. See § "Link codes
  CRUD" below. The layout hides the range picker here.
- `/licenses` — Licenses (`routes/licenses/+page.{svelte,server.ts}`): one row per license we've issued. See § "The
  licenses list" below. The layout hides the range picker here too.

### Shared layout

`routes/+layout.svelte` is the only shell: a sticky header with the brand, the page nav (Acquisition / Product /
Licenses / Link codes, active page marked with `aria-current="page"` and the accent background), and the range picker
(`7d` / `30d` / `90d`, default `30d`). The picker writes `?range=` and keeps the current pathname and `?country=`, so
switching range on `/product` stays on `/product`. It's hidden on the two ledger pages, listed in `pathsWithoutPicker`.
The "Updated HH:MM" stamp reads `page.data.updatedAt` (set by whichever data page is active; absent on both ledger
pages).

Beside the picker the header shows the dates in view (`formatWindow`, like "2026-09-11 – 2026-10-10"), and on `/` only
(`pathsWithSteps`) a ‹ and › that step the window by the range's length. § "Selection state" has the window math.

The ranges and the window math live in client-safe `#lib/time-range.ts` (`timeRanges`, `rangeDays`, `viewWindow`,
`stepEnd`, `normalizeEnd`, `funnelDaysFor`, `selectionQuery`), which `#lib/server/types.ts` re-exports in part, so the
layout can import them without crossing the boundary gotcha below.

## Data-loading split

`fetch-all.ts` is structured as:

1. **Per-source loaders** (`fetchFunnelSource`, `fetchUmamiSource`, `fetchCloudflareSource`, …): each wraps one source
   with its env-var guard (`guardedFetch`) and the 20s `withTimeout` cap. One place per source.
2. **Per-page composers**: `fetchAcquisitionData` runs funnel + Umami + Cloudflare + GitHub + GitHub-stars + PostHog in
   parallel; `fetchProductData` runs active installs, Cloudflare (the reach line), the funnel (all countries, for
   D7/D28), GitHub (the latest release), Paddle, license, feedback-and-errors, settings-adoption, and feature-usage (the
   last two from the nightly rollup). Each page's `+page.server.ts` re-resolves the selection from the URL and calls its
   composer, so a page fetches only what it renders.
3. **`fetchDashboardData`**: all twelve sources, used by the report endpoint (`api/report/+server.ts`) which dumps every
   section at once. It loads the Product sources exactly as `fetchProductData` does (same funnel length, same rollups),
   so the report and `/product` read the same numbers. `fetch-all.subset.test.ts` pins all three key sets.

The funnel is the last 181 UTC days (180 complete plus today), or 400 when a stepped-back window and its rolling line
reach further (`funnelDaysFor`), each length cached on its own (a non-top `?country=` adds that country's slices).
`/product` and the report ask for 181 on 7d/30d and 400 on 90d (`productFunnelDays`: 90 + 90 final D28 cohorts need
209), the two lengths `/` already caches, so they add no entry of their own. The funnel is still gated on the worker
admin token, with Umami and Paddle degrading to dashes inside. It needs no env vars of its own, reusing the worker admin
token, the Umami credentials, and the Paddle key already present (Listmonk signups arrive via the api-server, so no
Listmonk secret reaches the dashboard). Each source returns `SourceResult<T>` (ok+data, or an error string the UI shows
as "Couldn't load this data").

`AcquisitionData` also carries `umamiSiteUrls`, which is **config, not a source**: the per-site Umami dashboard deep
links, built from the `UMAMI_*_WEBSITE_ID` env vars so the IDs live in exactly one place instead of being hardcoded in a
component. It has no `SourceResult` wrapper because it has no failure mode; a site whose ID isn't configured is `null`
and the UI drops that link rather than pointing at a broken page. `fetch-all.subset.test.ts` pins both that shape and
the fact that it's excluded from the "which sources does this page load" contract.

The 20s cap is load-bearing, not belt-and-braces: Workers `fetch` has no built-in timeout, so without it a single hung
upstream stalls the whole `Promise.all` until Cloudflare gives up with a 524 at 100 seconds, taking the entire page down
over one slow third party. Results cache via `cache.ts`: 5 minutes for 7d (and the funnel), 1 hour for 30d and 90d. One
exception: in "Feedback & errors", only the error-report listing caches. Feedback is read live so "Awaiting reply"
trails the board by the cron's lag alone, with no cache on top (see the "Awaiting reply" bullet under Key decisions).

Two cache rules, both because the dashboard and the Worker deploy in parallel and an entry outlives a deploy by its TTL:

- **Bump a source's cache key (`github-v2`, `paddle-v3`, …) whenever its cached shape changes.** An entry from an older
  build that lacks a new field reads as its default: a Paddle entry without `origin` would read as zero paid licenses,
  one without settings `kind` would leak state flags into preferences.
- **❌ Never cache a degraded answer from an older Worker** (a 404 read as null), or "Not available yet" outlives the
  Worker deploy.
- **❌ Never cache a partial answer from a multi-side source** either: `funnel.ts` caches only when the worker, Umami
  (per-country half included), and Paddle all answered, `funnel-countries.ts` only when Umami and the worker did, or a
  brief outage of one side shows as "couldn't load" for the whole TTL.

### The Cloudflare source is shared by both pages

`fetchCloudflareData` returns `downloads` (Download section, on `/`) AND `updateActivity` (the update-check reach, the
dotted line over `/product`'s daily actives) in one fetch. Both pages call `fetchCloudflareSource`. That's intentional,
not duplication: the source is cached per selection in `cache.ts`, so the two page loads share one cache entry rather
than re-fetching. Don't split the worker endpoints apart to "load less" — it would fragment the cache key and the
401/timeout degradation, for no gain.

### Nightly numbers

Active installs and feature usage come from the api-server's nightly rollup (`apps/api-server/src/admin/DETAILS.md` §
"Usage rollup"), since computing them per page load got D1 to refuse queries, the app's own included (2027-01-01).

- **Every section showing them prints how fresh they are** (`RollupFreshness.svelte`, `#lib/rollup.ts`): the last day
  counted and when. When the Worker says `stale`, that line turns into a warning, on the page and in the report. Money
  and errors per 100 installs show only the warning, since one small part of each is a rollup number.
- **Their stats end on the last day counted, ❌ never on the real yesterday** (`rollupToday`): between midnight and
  03:45 UTC, and after a failed night, yesterday has no row, and the tiles would all read a dash.
- **They aren't cached here**: the Worker reads one row, and a cached answer would hide a new night or a stale flag.

### What empties the cache

The Cache API is per data center, and a whole-zone purge (`purge_everything` on getcmdr.com) empties it, since this
Worker lives on that zone. That's why `/api/report` once refetched everything a page had cached a second earlier: a
website deploy purged the zone in between (2027-01-01 17:39:15 UTC, its deploy log against both Workers' logs). The
website deploy now purges its own hostname only (`infra/deploy-webhook/README.md`).

## Link codes CRUD

The `/links` page manages the `?r=` short codes that the blogs and the website expand into UTM params. It's the admin
front end for the api-server's `link-codes.ts` (`/admin/r-codes` CRUD over the `LINK_CODES` KV namespace).

- **Token stays server-side.** The page never holds the admin token. `+page.server.ts` resolves it via `dashboardEnv()`
  (the same `LICENSE_SERVER_ADMIN_TOKEN` the worker-backed sources use) and is the only code that touches it. The `load`
  lists the map; the `save` and `delete` form actions proxy writes. The browser bundle gets only the rows and a load
  error string — `pnpm build` confirms nothing token-bearing leaks past the client/server boundary.
- **Two modules, by boundary.** `#lib/link-codes.ts` is client-safe: validation (`validateLinkCode`, mirroring the
  api-server's `isValidCode`/`sanitizeUtmValue` so the form rejects bad input pre-round-trip), `toRows` (flatten +
  sort), and `exampleLink`. `#lib/server/sources/link-codes.ts` is server-only: `fetchLinkCodes` / `upsertLinkCode` /
  `deleteLinkCode`, each attaching the bearer token. The server action re-validates before proxying; the api-server is
  the final source of truth and re-validates again.
- **No caching here.** Unlike the metric sources, the admin list isn't cached: David edits it interactively, so the view
  must reflect live KV. The public `/r-codes.json` is the edge-cached path (≈5 min), so the page's description warns
  that edits take up to ~5 min to reach visitors.
- **Form UX.** One add/edit form (Edit copies a row's values in and locks the code field, since the code is the KV key);
  per-row Delete; inline validation/proxy errors via `fail(...)`; a live example-link preview. All `use:enhance` with
  `reset: false` so a failed save repopulates.

## The licenses list

`/licenses` renders the api-server's license ledger: one row per license, bought or handed out, newest claim first. It
exists because nothing else can answer "which codes exist and who holds them"; Paddle knows about money, and the app
knows only about the one license in front of it. The api-server owns the contract
(`apps/api-server/src/licensing/DETAILS.md` § The licenses listing): the fields, and what each `state` decides.

- **Two modules, by boundary**, as on `/links`. `#lib/licenses.ts` is client-safe: the response types (mirroring the
  api-server's by hand, since the two apps ship separately), the badge labels, `filterBySource`, and
  `summarizeLicenses`, plus `validateNote` (length and "a row was named", the only two things this side can judge).
  `#lib/server/sources/licenses.ts` is server-only: `fetchLicenses` over the shared `fetchWorkerEndpoint`, and
  `updateLicenseNote`, each attaching the bearer token. The page never holds the token.
- ❌ **No label may imply a Paddle subscription is still running.** `active` on a `paddle` row means we fulfilled the
  purchase, nothing more, so the badge reads "Issued" and the section caveat says to check Paddle before treating it as
  still paying. A unit test asserts no state label contains "active" or "subscription". Same reason an empty expiry
  reads "Never" only for a hand-issued license: a purchase's end date lives in Paddle and we don't hold it, so it gets a
  dash.
- **"Updates until"** (`updatesUntilLabel`): the day, "Forever" for a null window, and a dash when the api-server
  doesn't know or is too old to send it. A purchased subscription reads "While subscribed": the condition, never a claim
  that it's met.
- **The attention panel leads the page**, above the table, whenever `summarizeLicenses` reports an `undelivered` row
  (minted, never emailed: someone paid and is waiting), an `unfinished` one (claimed, never minted, which is the shape a
  died delivery leaves), an orphan code, or a missing one. Otherwise it collapses to one quiet line, so an all-clear
  reads as deliberate rather than as a page that failed to load. A failed load renders the error and nothing else: "no
  licenses" and "couldn't ask" are opposite answers, and the second must never pass for an all-clear.
- **No caching**, for the `/links` reason: the page is opened mid-delivery or right after handing a license out, and a
  five-minute-stale "not emailed" would send David chasing a problem that's already fixed. One D1 read plus a KV scan.
- **Hand-issued rows carry an accent badge and their own filter**, since evaluation and thank-you licenses are a group
  David tracks on purpose, separately from purchases.
- **The note is the one thing this page writes.** An inline "Edit" opens a native `<dialog>` (Esc and the focus trap
  come from the platform) holding the current note, so editing is an append in practice and the whole text is what
  saves. The `saveNote` form action proxies to `PUT /admin/licenses/:transactionId/note` with the server-only token,
  then the page reloads so the table shows what landed rather than what was typed. A rejection reopens nothing: the
  dialog never closed, and the api-server's own message is shown verbatim (it owns the rules, including that a
  hand-issued license can't be left without a note).
  - **What belongs in it**: facts about the LICENSE. Why it exists, what's happened since, what to do next. Facts about
    the PERSON live in David's vault (`Cmdr customers and prospects.md`), and keeping that line is what stops the two
    becoming half-complete copies with no rule for which to trust.
  - The textarea has no `autofocus`: `showModal()` focuses the first focusable descendant, and the hidden
    `transactionId` input isn't one, so the caret lands in the textarea anyway. Adding the attribute trips
    `a11y_autofocus` in `svelte-check` (which `eslint` does NOT catch, so the two lanes disagree about it).
- **Nothing else here writes.** Minting and revoking stay behind `/admin/generate` and `/admin/revoke` with their own
  guardrails (a mint refuses without a note). ❌ Don't grow this page into a repair tool: an orphan code needs a human
  to decide whether to honor, ledger, or ignore it.

## Selection state

The shared `DashboardSelection` (`{ range, end }`) is resolved from `?range=` and `?end=` in `+layout.server.ts` (for
the picker UI) and again in each `+page.server.ts` (for that page's fetch); both call the same `resolveSelection`, so
they agree. An unknown or retired range (`today`, `24h`, an old `?day=` link) falls back to `30d`.

**Stepping back (`?end=`).** `end` is the last day (inclusive) of a past window; no `end` is the window ending today.
The URL shape leaves room for a custom period later (a `?start=` beside `end`), and a link to a past period reloads onto
it.

- **The current window** is the range's complete days plus today, partial (`viewWindow(range, null)`: 31 columns for
  30d), as the charts always drew it. A past window is exactly the range. Back from today lands on the range just before
  the current window's complete days, so consecutive windows tile with no gap or overlap.
- **Forward stops at today's window**: a step whose `end` would reach yesterday or later drops `end` (`stepEnd` → null),
  so the today-is-partial handling applies unchanged. `normalizeEnd` reads the same way, plus a malformed or impossible
  day as today's window, and pulls a day too old up to the oldest window that fits.
- **The floor is `earliestStart`**: the 400-day fetch (the worker's `?days=` ceiling, about a year) minus the six days
  the 7-day rolling line needs before the window. ‹ is disabled past it.
- **Switching range keeps `end`**, so 30d → 7d shows that window's last seven days.
- **What follows `end`**: the trend charts, the breakdown pies, and the country map and table, the funnel sections. The
  stats grids stay on their fixed windows ending today (David's call to revisit, 2026-11-10), and so does every other
  source (Awareness, Interest, Download, all of `/product`): they read APIs that answer windows ending now (Umami stats,
  PostHog intervals, the worker's range names), so `/` says so in a line above them, and `/product` shows today's dates
  with no ‹ ›. Each source maps the range to its own API's window; the one gap is the worker's `/admin/downloads` and
  `/admin/update-activity`, which take no `90d`, so `cloudflare.ts` asks for `all` and trims to the window (`sinceDay`;
  update activity keeps two ranges, `updateActivitySince`, § "Product page"). On `/`, `?country=` is separate client
  state (§ "Acquisition trends").

## Componentization

- Section components take their `SourceResult<…>` props plus `selection` (so `ErrorState` can build the "Try again"
  link). They own their own local interaction state — e.g. `DownloadSection` owns the timeline zoom window and the
  per-day pie tooltip; `CountryTable` owns its hover tooltip and shares the parent's zoom window via props.
- Shared presentational pieces: `MetricRow`, `MetricTable`, `StatTile` (a `/product` headline tile with its (i)),
  `SectionDescription` (the "what + how reliable" blurb) and `Methodology` (the "how this is measured" note), both only
  on `/`'s Awareness, Interest, and Download sections and the ledger pages, `ErrorState` / `EmptyState` /
  `BetaEmptyState`, `ExternalLinks`.
- Pure data shaping lives in `#lib/chart-helpers.ts` (stacking, `aggregateBy`, `buildTimeline`, etc.), formatting in
  `#lib/format.ts`, and color tokens in `#lib/colors.ts`. These are client-safe modules.

## Client/server boundary gotcha

SvelteKit forbids importing `#lib/server/*` as a runtime value into browser-bundled code (components, route `.svelte`
files). Type-only imports (`import type { DashboardSelection, SourceResult } from '#lib/server/types.js'`) are fine. A
runtime value import (e.g. a `const`) trips `vite-plugin-sveltekit-guard` at BUILD time — and `svelte-check` does NOT
catch it. So always run `pnpm build`, not just `pnpm check`, after touching imports across that boundary. Client-shared
runtime values live in the `#lib/*.ts` modules outside `server/` (`#lib/funnel.ts`, `#lib/feedback-and-errors.ts`,
`#lib/money.ts`, `#lib/format.ts`, and the rest under § Key files).

## Key files

- `src/app.css`: Tailwind v4 theme (dark palette matching getcmdr.com). `src/app.d.ts`: the `App.Locals` identity type.
- `src/routes/+layout.svelte`: shared shell (header, page nav, range picker). `src/routes/+layout.server.ts`: resolves
  the shared `DashboardSelection` from `?range=` once for the layout.
- `src/routes/+page.{svelte,server.ts}`: Acquisition page (funnel/Umami/Cloudflare/GitHub/PostHog subset).
  `src/routes/product/+page.{svelte,server.ts}`: Product page (active installs, Cloudflare reach, funnel, GitHub,
  Paddle, license, feedback, settings adoption, feature usage). `src/routes/links/+page.{svelte,server.ts}`: Link codes
  CRUD (`load` lists, `save`/`delete` form actions proxy). `src/routes/licenses/+page.{svelte,server.ts}`: the license
  ledger (`load` lists, `saveNote` edits a note).
- `src/routes/api/report/+server.ts`: the agent-readable plain-text report endpoint. It only fetches (via
  `fetchDashboardData`) and responds. The formatting imports no SvelteKit-only modules, so a plain unit test reaches it:
  `format-report.ts` (the funnel and acquisition stages, and `formatReport`), `product-report.ts` (the Product page's
  story in its order, from the same pure helpers the page renders with, never its own math), and `report-writer.ts` (the
  line collector both share). `format-report.test.ts` pins the whole output as golden strings across four fixtures
  (`report-fixtures.ts`: everything loaded, everything down, everything empty, and a mixed one before the first nightly
  count), so any wording, ordering, or spacing change is a deliberate act.
- `src/lib/server/fetch-all.ts`: per-source loaders, per-page composers (`fetchAcquisitionData`, `fetchProductData`),
  and the all-sources `fetchDashboardData`.
- `src/lib/server/types.ts`: `TimeRange`, `DashboardSelection`, `SourceResult`, time window + selection helpers.
- `src/lib/server/cache.ts`: CF Cache API wrapper with an in-memory Map fallback wherever `caches` is absent (`vite dev`
  under Node, unit tests).
- `src/lib/server/sources/`: data source modules (one per external API).
- `src/lib/components/sections/`: one component per dashboard section. `src/lib/components/`: shared UI (CountryTable,
  MetricRow/MetricTable, ErrorState/EmptyState/BetaEmptyState, SectionDescription, Methodology, ExternalLinks, Chart,
  StackedBarChart, MiniTimeline, PieChart (the Download section's tiny per-day pie), DonutChart (the breakdown and
  referrer pies)).
- `src/lib/{format,colors,chart-helpers}.ts`: client-safe formatters, color tokens, chart data-shaping helpers.
- `src/lib/acquisition-stats.ts` (the stats grid, rolling rates, axis ticks), `acquisition-series.ts` (funnel rows →
  each chart's numerator and denominator), `acquisition-countries.ts` (country table join), `acquisition-by-country.ts`
  (client-side country rows, stacks, split bar), `country-colors.ts`, `daily-chart.ts` (`DailyChart.svelte` geometry),
  `pie-slices.ts` (`DonutChart.svelte` folding, colors, ring geometry), and `referrer-slices.ts` (Umami referrer rows →
  pie slices): client-safe, each with its Vitest file. Same for the country section's `count-color-scale.ts`,
  `country-table.ts`, `country-geo.ts`, and `world-map-shapes.ts` (§ "The country map and table"), drawn by
  `WorldMap.svelte`.
- The Product page's client-safe math, each with its Vitest file, all shared with the report (§ "Product page"):
  `product-stats.ts` (the six tiles), `active-installs.ts` (the reach line, new vs returning, installs by OS),
  `rollout.ts` (latest release, rollout headline, version stack), `versions.ts` (`compareVersions`, the one version
  order, mirroring the Worker's), `version-colors.ts`, `money.ts`, `onboarding-funnel.ts`, `settings-adoption.ts`
  (preferences only, top moved), `feature-usage.ts` (share and its change), `trend-row.ts`.
- `DailyChart.svelte` (SVG day columns or rate dots + rolling line), `StatsGrid.svelte`, `TrendRow.svelte`, and
  `InfoPopover.svelte` (the (i): hover, focus, or tap; Escape closes).
- `src/lib/link-codes.ts`: client-safe `?r=` helpers (validation mirroring the api-server, row flattening, example
  link), shared by the `/links` page, its server action, and tests.
- `src/lib/licenses.ts`: client-safe license-ledger helpers (response types, badge labels, source filter, the
  `summarizeLicenses` roll-up, and `validateNote`), shared by the `/licenses` page and tests.
- `StackedBarChart.svelte`: discrete per-day stacked bars (plain elements, not uPlot) with an exact-numbers hover/focus
  tooltip; used for the Download section's by-source new-installs chart. The rollout chart is a `DailyChart` stack.
- `vite.config.ts` (the SvelteKit plugin and its adapter-cloudflare config), `vitest.config.ts`.
- `cloudflare.config.ts`: the Worker (name, custom domain, `workersDev`/`previewUrls` off, non-secret vars).
- `src/env.ts`: every env var the dashboard reads, declared with `defineEnvVars` (§ Deployment and env vars).

## Data sources

Each source under `src/lib/server/sources/` exports a typed fetch returning `SourceResult<T>`:

- `umami.ts` (JWT login): page views, visitors, and referrers for veszelovszki.com, getcmdr.com, and getprvw.com, plus
  getcmdr.com's countries and download events and getprvw.com's pages. The daily series (`fetchUmamiDailyTraffic`,
  `fetchUmamiDailyEventSeries`) split a long window into spans of at most `umamiMaxDaySpanDays` (`umamiDaySpans`): past
  about seven months Umami ignores `unit=day` and answers monthly buckets in the same shape, which read as a few huge
  days (210 days came back daily, 230 monthly; Umami v3, curl, 2026-11-10).
- `cloudflare.ts` (Bearer via `LICENSE_SERVER_ADMIN_TOKEN`): downloads (by version/OS/arch/country/source, raw +
  same-day-deduped; a row from a Worker older than the `os` field reads as `macos`, the only OS it served) and per-day
  update-check activity by version, from `/admin/downloads` and `/admin/update-activity`.
- `active-installs.ts` (Bearer via `LICENSE_SERVER_ADMIN_TOKEN`): the nightly `active-installs` rollup, the heartbeat
  population per complete UTC day (`dau`, `newInstalls`, `appHours`, `wau`, `mau`, `byVersion`, and `byOs`, which the
  daily actives tooltip lists and an older Worker omits) plus per-version windows of 7, 30, and 90 complete days (the
  errors-per-100 denominator). The Worker owns the definitions (`apps/api-server/src/admin/DETAILS.md` § "Active
  installs"). § "Nightly numbers".
- `rollup-endpoint.ts` (shared helper): `fetchRollup(env, name)`, for the two rollup-backed sources.
- `paddle.ts` (Bearer): every completed transaction, all time, in one fetch cached once for every range (`paddle-v3`);
  `#lib/money.ts` windows it, so revenue, purchases, and paid licenses read one list. It parses `origin` (first purchase
  or not) and `details.payout_totals` (the payout currency). Pagination follows Paddle's `next`, a full URL, and refuses
  one that points off `https://api.paddle.com/`, since the request carries the API key. Paddle's filter operators are
  uppercase (`created_at[GTE]`); a lowercase one is silently ignored and returns everything (Paddle docs, 2026-11-17).
  The funnel's purchases column (`fetchPaddlePurchasesByDay`) counts first purchases only, through the same
  `isFirstPurchase`.
- `github.ts` (optional Bearer): release download counts per asset, with `draft` and `prerelease` so the rollout skips
  both; star history (daily + cumulative) for cmdr and mtp-rs.
- `posthog.ts` (Bearer personal API key): pageview trends via the HogQL query API (EU endpoint).
- `license.ts` (Bearer admin token): activation count + active devices from `/admin/stats`.
- `licenses.ts` (Bearer admin token): the whole license ledger plus the orphan and missing codes, from
  `/admin/licenses`, for the `/licenses` page, and `updateLicenseNote` over `PUT /admin/licenses/:transactionId/note`.
  Uncached and not part of any page composer: the page's `load` calls it directly. See § "The licenses list".
- `feedback-and-errors.ts` (Bearer via `LICENSE_SERVER_ADMIN_TOKEN`): in-app feedback + error-report bundle metadata
  from `/admin/feedback?range=all` and `/admin/error-reports?range=all`, each fetched once and windowed to the range in
  TypeScript. So "Awaiting reply" (`awaitingReply`, however old) and the list come from one response, and "error reports
  since vX" counts from the release's publish time whatever the picker says (`allErrorReports`). Pure helpers + row
  types in client-safe `#lib/feedback-and-errors.ts`.
- `funnel.ts` (Bearer + Umami + Paddle): the per-UTC-day funnel behind the trend charts, the breakdown pies, and the
  report's daily funnel (181 days, or 400 for a deep stepped-back window), joining `/admin/funnel` with Umami per-day
  visitors, pageviews, and clicks, and Paddle purchases, plus per-country slices for the top 20 (§ "Acquisition
  trends"). Per-day `downloadsByRef`, `downloadsByReferer`, and `downloadsByUaFamily` feed the three pies (rolled up by
  `aggregateChannels` / `aggregateReferers` / `aggregateUaFamilies` in `#lib/funnel.ts`). Cache: `funnel-v4` once for
  everyone per fetch length, `funnel-extra-v2` per non-top `?country=`.
- `funnel-countries.ts` (Bearer + Umami): the per-country map and table over the selection's window (`days` = 7/30/90,
  plus `end` for a past one, cached per window as `funnel-countries-v2`). Three parallel calls: Umami
  `metrics?type=country` for visitors, Umami `/events?event=download` (paginated, 1,000 a page) tallied by each row's
  country for every country's clicks, and `/admin/funnel/countries?days=N&end=` for downloads, installs, and pooled
  D7/D28. No Umami aggregate groups a custom event by country: `metrics?type=country&event=` and `/breakdown` count
  pageviews only and answer `[]` (verified on anal.veszelovszki.com, Umami v3, curl, 2026-11-10); the listing's tallies
  matched the per-country `metrics?type=event&country=XX` there.
- `settings-adoption.ts` (Bearer via `LICENSE_SERVER_ADMIN_TOKEN`): per-setting adoption from `/admin/config-shape`,
  resolved against the per-version defaults manifest before it leaves the server (§ Settings adoption).
- `feature-usage.ts` (Bearer via `LICENSE_SERVER_ADMIN_TOKEN`): per-feature installs and events from the nightly
  `feature-usage-<range>` rollup, which holds both windows (§ Feature usage). Types and views in client-safe
  `#lib/feature-usage.ts`.
- `worker-endpoint.ts` (shared helper): `fetchWorkerEndpoint(token, path)`, used by the worker-backed sources.

## Active installs: real numbers, reach as context

The opt-out rate is deliberately unmeasurable: an install that opts out of analytics sends nothing at all, not even an
"I opted out" bit, and that rule stays. So the heartbeat's daily actives undercount by an unknown amount.

- **Decision/Why (David's call 2026-11-17): print the heartbeat's real numbers, and show the update-check reach only as
  context**: a faint dotted line over the daily-actives chart (`reachByDay`, `#lib/active-installs.ts`) and a "checked
  for updates" figure beside each day in the report. The page used to print a `floor–reach` range as THE number; a range
  whose high end is addresses, not installs, read as more precise than it is, and every tile and rate needs one
  population to divide by.
- **The reach**: distinct update-checking addresses that day (`/admin/update-activity`, summed across versions). Update
  checks ride a SEPARATE consent, so installs with analytics off appear there. It's not an upper bound, and the (i) says
  so: a shared connection counts a household or office once, a changing home address counts one install more than once
  across days, and an install with `updates.autoCheck` off never appears. It can land below the daily actives (NAT, or a
  check that didn't fire); ❌ that never means the fleet shrank.
- **A day the update endpoint doesn't cover gets a null reach, never a zero**: the line breaks there. The two endpoints
  answer different ranges (the update one trims an `all` answer for 90d), and a zero would read as "nobody checked".

## Settings adoption

The heartbeat's config shape carries only what a user CHANGED (`settings.json` is sparse by design), so on its own it
measures deviation and never adoption: an absent key means EITHER "still on the default" OR "the setting didn't exist in
that build". Sending every default with every beat would answer that and was rejected as wasteful, so the answer is
resolved here instead, joined on the `app_version` every heartbeat already carries:

    effective = override ?? defaults[newest manifest entry at or below the install's app version][key]

- **The manifest** is `src/lib/server/settings-defaults.gen.json`, generated from the desktop settings registry by
  `apps/desktop/scripts/gen-analytics-defaults.ts` and pinned to it by the `settings-defaults` check. ❌ Never hand-edit
  it. Entries are sparse along the version axis (written only where a default moved) but COMPLETE within an entry, which
  is what lets an absent key mean something. Its `promotedThrough` stamp exists for that check; resolution never reads
  it.
- **A key missing from the resolved entry means the setting did not exist in that build**, so that install drops OUT of
  that setting's denominator instead of counting as a default. Get this wrong and every newly added setting silently
  corrupts its own adoption number for every older install still running. `settings-defaults.test.ts` pins it.
- **An install on a version older than the manifest's first entry can't be resolved at all.** Those are counted in
  `unresolvedInstalls` and surfaced in the UI, ❌ never folded into a denominator.
- **Resolution runs server-side** (`src/lib/server/settings-defaults.ts`), so the manifest never reaches the browser
  bundle; the client gets the aggregate plus the client-safe views in `#lib/settings-adoption.ts`.
- **A value someone set back to the default counts as being on the default.** Persistence is structural, not a value
  compare, so a deliberate choice equal to the default is persisted explicitly; what adoption asks about is what the app
  runs with.
- **Preference or state comes from the registry's typed tag, ❌ never from the id.** A desktop setting tagged
  `kind: 'state'` is remembered UI or onboarding state (a hint seen, a toast collapsed), not something a person chose.
  The generator writes the manifest's top-level, sorted `stateKeys` from those tags, keeping a retired state key that
  left the registry (old installs still send it); a key in the registry always follows the registry
  (`apps/desktop/src/lib/settings/DETAILS.md`). `resolveAdoption` stamps `kind: 'preference' | 'state'` on each
  `SettingAdoption` server-side, so `stateKeys` never reaches the browser. The settings table shows preferences only
  (`preferencesOnly`), the 15 most-moved first (`topMoved`), the rest behind "Show all"; the state flags feed the
  Onboarding section and the Money card's upgrade nudge.
- **A default that moved inside the window** (`defaultLabel: null`) shows the newest build's default
  (`latestDefaultLabel`) and "moved in vX" (`defaultMovedIn`, the manifest version where it last moved).

## Feature usage

The Product page's full-width table and the report's "Feature usage" section render the nightly feature usage: per
`feature-status.json` feature, distinct installs, their share of the range's active installs (heartbeat population),
event count, and a breakdown.

- **The feature → event mapping is the api-server's**, `featureUsageDefinitions` (`apps/api-server/src/admin/DETAILS.md`
  § Feature usage). ❌ Never add a second copy here: the dashboard renders whatever features come back, so a new mapped
  event needs no dashboard change.
- **`everSeen: false` renders "no data yet", never 0%** (`formatFeatureShare`): an event no release has sent can't say
  anything about adoption. A shipped event nobody fired is a real 0%.
- Rows sort most-used first, never-seen last (`sortFeatureUsage`); the report then lists what each row counts
  (`sources`), and the table shows the same on hover.
- **Two windows of complete days** (`fetchFeatureUsagePeriods`): the range through the last day counted and the same
  length before it, for the share's change in percentage points (`shareChange`).
- **The change is a dash when the comparison isn't honest**: the feature's `firstSeenAt` falls after the previous window
  began (its zero there means "not stored yet", not "nobody used it"). `firstSeenAt` is a lower bound for a
  prop-filtered match, which is acceptable.
- **"vs. previous" is a dash for every feature until the previous window starts after the first stored feature event
  (2026-09-24)**, so the 30d column fills in from 2026-11-24 and 90d later. That's the `firstSeenAt` rule above working
  as designed, not a bug.

## Product page

`/product` answers "do people use Cmdr, and does it get better?" (render order: § "Routes and sections"; columns: §
"Product page layout"). The same rules as § "Acquisition trends" hold everywhere on it, and the report's Product half
(`product-report.ts`) calls the same helpers, so the two can't disagree.

- **Complete days only.** Today (UTC) is partial: in no tile, stat, or headline, faded on the funnel's charts, and
  absent from the heartbeat's (§ "Nightly numbers"). Every stat takes an exclusive `end` day; every rate is a ratio of
  sums.
- **The tiles read the last complete day** (`#lib/product-stats.ts`; for the heartbeat's, the last one counted), each
  against the picker's N (7/30/90):
  - WAU / MAU: distinct installs with a beat in the 7 / 28 days ending that day (28 is four whole weeks, so the weekday
    mix never shifts it), against the value N days earlier.
  - Stickiness (Σ DAU ÷ Σ MAU), hours per active day (Σ app hours ÷ Σ DAU), and D7: the last N complete days (or final
    cohorts) against the N before. A window the data doesn't fully cover is a dash.
  - Paying share: paid licenses (first purchases through yesterday) ÷ MAU, against N days earlier, in points. A trend
    signal, not a conversion rate: refunded purchases still count, one license can cover several Macs, and a licensed
    install with analytics off is paid but not in MAU.
  - Analytics on (`analyticsOnTile`, also in the report's Active use): Σ DAU ÷ Σ update-checking addresses over the last
    N complete days against the N before, in points; any window day without update-check data makes it a dash. Addresses
    aren't installs: a shared connection counts once (pushes it up), a laptop on several networks or an install that
    updated mid-day and checked from two versions counts more than once (pushes it down), and auto-check off is
    negligible (about 3 of 541, 2026-11). Read it as roughly ±10 pp. The Cloudflare source keeps two ranges of update
    activity for the previous window (`updateActivitySince`; 7d asks the Worker for `30d`, the rest for `all`).
- **Null is unknown.** Before the first nightly count (or on an api-server without it: the two deploy in parallel) a
  section reads "Not available yet", never zeros.
- **Release rollout** (`#lib/rollout.ts`): "X% of active installs ran vLatest on 2026-08-01, N days after its release",
  from heartbeat `byVersion` ÷ DAU. Latest = the newest GitHub release that's neither a draft nor a prerelease, its
  tag's `v` stripped; without one, the newest version any install ran, with no day count. When that fallback is because
  the GitHub source didn't load (an expired `GITHUB_TOKEN` 401s), the headline says "GitHub couldn't load, so its
  release date is unknown" (`why: 'githubUnavailable'`), so an outage never reads as "no release". Published after the
  last day counted: "came out after 2026-08-01, the last day counted" (no share, never "−1 days"); published on it: "its
  release day". The chart stacks every version in view (oldest at the bottom), § Color coding.
- **Money** (`#lib/money.ts`): revenue over the N complete days per currency, ❌ never summed across currencies (payout
  currency when Paddle reports one), gross of refunds, its change a dash when the previous window took nothing in that
  currency. First purchase = Paddle `origin` `web` or `api`, an allowlist: renewals, card updates (often zero-value),
  plan changes, and one-off charges aren't new paying users. The purchases list still shows today's, marked "today".
- **Onboarding** (`#lib/onboarding-funnel.ts`): an explicit ordered list of state flags (a test pins each to a
  `stateKeys` entry): the steps in onboarding order (granted Full Disk Access, then finished onboarding), then
  discovered hints, the one that means a snag, and the ones closed by hand. A flag's share is over the installs whose
  build has it, ❌ never counting an older build as a no; under five eligible a row prints "n of m" and no share. A
  capability-gated hint's share also counts installs that could never see it (the * and the (i) say so). The row labels
  are drafts awaiting David's review.
- **Full Disk Access is a raw read**: `fdaGranted` is runtime state the heartbeat adds beside the settings, not a
  manifest key, so `/admin/config-shape` returns it as `fullDiskAccess` (per version, macOS installs only, granted or
  not) and `fullDiskAccessCounts` sums it into `SettingsAdoption.fullDiskAccess` (null against an older Worker). Only
  builds from `fdaReportedFrom` (0.62.1) count: earlier ones sent the FDA gate's state, which reads true for a declined
  grant and after every launch past the wizard (`apps/desktop/src-tauri/src/analytics/DETAILS.md`).
- **Inbox**: errors per 100 installs by version over the range's complete days (reports ÷ `windows[N].byVersion[v]`, an
  install that upgraded counts under both versions; under five installs, no rate). "N new error reports since vX" counts
  from the release's publish time, whatever the range. In `/api/report`, the "Error reports: N" count, by kind, and the
  by-version fallback (no heartbeat window) count complete days only; the by-day list keeps today, marked partial. The
  page's own "Error reports" tile still counts today.

## Product page layout

- **One column, two from 1280px (`xl`), three from 1920px (`3xl`, a named breakpoint in `app.css`).** ❌ Not
  `min-[1920px]:`: Tailwind sorts that arbitrary variant before `xl`, so `xl:grid-cols-2` wins and the third column
  never shows (verified 2026-11-19, Tailwind v4, screenshot). `/product` gets a 2560px content cap (`pathsWide` in the
  layout), the other pages keep 1800px.
- **The order and spans fill every row in both layouts, so there's no hole and reading order = DOM order.** Usage,
  Retention, Money, and Onboarding take one column each; Release rollout and Feature usage span two; Feedback & errors
  spans two in the 2-column layout and one in the 3-column one (beside Feature usage); Settings spans all. Usage sits
  beside Retention because both are two stacked trend rows, so the row heights match.
- **Inside a card, width comes from container queries, not the viewport**: `TrendRow` puts its stats beside the chart
  only when the row is 48rem+ (`@3xl`), and Money's figures and Feedback's two tables do the same with `@container`. On
  `/`, the sections are full width, so `TrendRow` reads as before.
- **No chart reacts to the mouse wheel** (David's call 2026-11-19: scroll-to-zoom hijacked page scrolling). Hover
  tooltips stay. `Chart.svelte`'s `xMin`/`xMax` fix a window; there's no zoom state anywhere.

## Local QA against a local worker

The download/update-activity/feedback/error charts come from the api-server worker (default `https://api.getcmdr.com`).
To QA against seeded data with zero production impact, run the worker locally and point the dashboard at it via
`WORKER_BASE_URL`:

1. From `apps/api-server/`, start the worker on a local D1 with seeded rows:
   ```bash
   pnpm exec wrangler d1 migrations apply TELEMETRY_DB --local
   pnpm exec wrangler d1 execute TELEMETRY_DB --local --file=scripts/seed-local-telemetry.sql
   pnpm exec wrangler dev --port 18900 --var ADMIN_API_TOKEN:local-qa-token
   ```
   The seed uses dates relative to `now`, includes a same-day duplicate IP (dedup), a pre-migration NULL-source row, and
   a 0.24→0.25 update rollout.
2. In `.env`, set `WORKER_BASE_URL=http://127.0.0.1:18900` and `LICENSE_SERVER_ADMIN_TOKEN=local-qa-token`, then
   `pnpm dev:dashboard`.

`WORKER_BASE_URL` is unset in production (sources fall back to `api.getcmdr.com`). Sources without local creds (Umami,
Paddle, PostHog) show "Couldn't load" and don't block the worker-backed charts.

## Deployment and env vars

A Worker with static assets, `cmdr-analytics-dashboard`, configured in `cloudflare.config.ts`. Auto-deploys on push to
`main` when `apps/analytics-dashboard/` changes (`.github/workflows/deploy-dashboard.yml`: checkout, install,
`pnpm build`, `cf deploy --prebuilt`). The build writes the Worker, its assets, and the resolved config to
`.cloudflare/output/v1/`, and `cf deploy --prebuilt` from the app dir ships exactly that; never deploy without building
first. `cf deploy --prebuilt --dry-run` checks a build and lists its bindings, with no credentials and no upload.

- **Why `cf`, Cloudflare's CLI**: adapter 10 builds on `@cloudflare/vite-plugin` 2, which reads only
  `cloudflare.config.ts`, and plain `wrangler deploy` can't ship its output. `cf init` and `cf migrate` answer "cf does
  not support SvelteKit projects yet" (`cf` 1.4.0, 2027-01-01, cloudflare/cf#1000): that's their setup wizard only, and
  deploying the adapter's output is what SvelteKit's docs prescribe.
- **Gotcha: `cf deploy` stops in CI when the Worker's last change came from the raw API, or from a Cloudflare dashboard
  edit that differs from the config** (Wrangler only warned). The live Worker keeps running. So change secrets with the
  command below, never through the API or the web UI. If a deploy is blocked, check that nothing on the Worker needs
  keeping, then run `pnpm exec cf deploy --prebuilt --force` once from a fresh build. Not yet tried on the live Worker:
  after the first secret change with that command, check that
  `GET /accounts/<id>/workers/services/cmdr-analytics-dashboard` doesn't report `last_deployed_from: api`.
- **Secrets survive every deploy**: `cf` uploads with `keep_bindings` for them, as Wrangler does. They aren't declared
  in the config on purpose: a declared one that's missing would stop the deploy, and the app renders without any of
  them.

- **Custom domain**: `analdash.getcmdr.com` is a Workers custom domain declared in `cloudflare.config.ts` `domains`, so
  the deploy owns its DNS record; the infra repo's tofu deliberately has no record for it. The Access app binds to the
  hostname (infra `cloudflare/access-apps.tf`), so it needed no change in the move off Pages.
- **No other hostname**: `workersDev` and `previewUrls` are `false`. Either would serve the Worker outside Access (only
  the in-app gate would stand).
- **Manual setup (not in code)**: `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID` in GitHub repo secrets (the token
  needs Workers Scripts and Workers Routes edit), the secrets below on the Worker, and the Access app.

If the Access application is ever recreated, its audience tag changes and the constant in `src/lib/server/access-jwt.ts`
must change with it, or every request starts 403ing. Read the current values with the CF API (needs
`Access: Apps and Policies → Read` and `Access: Organizations → Read`):

```bash
curl -s -H "Authorization: Bearer $CLOUDFLARE_API_TOKEN" \
  "https://api.cloudflare.com/client/v4/accounts/$CLOUDFLARE_ACCOUNT_ID/access/apps"
```

Every variable is declared once, in `src/env.ts` (`defineEnvVars`), and read through `$app/env/private`, which only
server code can import. `src/lib/server/env.ts`'s `dashboardEnv()` assembles them into the `DashboardEnv` the sources
take; the composers in `fetch-all.ts` take that env as a parameter, so tests pass one by hand. SvelteKit fills the
values when the app starts: from the Worker's `env` (secrets plus the config's `bindings.text` vars) on Cloudflare, from
`.env` plus those vars under `vite dev`. A missing required var becomes `''` and an empty optional one `undefined`, so a
dashboard missing one key still renders every other source. Copy `.env.example` to `.env` and escape a literal `$` as
`\$`.

Non-secret config is the `bindings.text` entries in `cloudflare.config.ts` (all of it public already):

- `UMAMI_API_URL`: `https://anal.veszelovszki.com`. `UMAMI_USERNAME`: `admin`.
- `UMAMI_WEBSITE_ID`: getcmdr.com. `UMAMI_BLOG_WEBSITE_ID`: veszelovszki.com. `UMAMI_PRVW_WEBSITE_ID`: getprvw.com.
- `POSTHOG_PROJECT_ID`: `136072`. `POSTHOG_API_URL`: `https://eu.posthog.com` (must be EU).

Secrets are Worker secrets, never in code. Set one from the app dir with the value on stdin:
`… | pnpm exec cf workers secrets update NAME --worker cmdr-analytics-dashboard --type secret_text`. Sops is the source
of truth for each; the Worker holds copies, so a rotation updates both:

- `UMAMI_PASSWORD`: `secret UMAMI_PASSWORD` (rotation recipe: the maintainer's Umami tooling note).
- `PADDLE_API_KEY_LIVE`: `secret PADDLE_LIVE_API_KEY` (live, not sandbox).
- `POSTHOG_API_KEY`: `secret POSTHOG_API_KEY`, the personal `phx_...` key (not the public `phc_...`).
- `LICENSE_SERVER_ADMIN_TOKEN`: `secret CMDR_ADMIN_API_TOKEN`, the api-server's `ADMIN_API_TOKEN`.
- `GITHUB_TOKEN`: `secret DASHBOARD_GITHUB_TOKEN`, a fine-grained read-only token (public repos, no permissions).
  Optional: it only lifts the public-repo API rate limit.

### Runbook: the move from Pages to a Worker (2026-12-02)

Kept as the recipe for recreating the Worker or moving a hostname onto one. All six steps are done. It ran on adapter 9
and Wrangler, so read its `wrangler.jsonc` fields as their `cloudflare.config.ts` counterparts.

1. Adapter 9 plus `wrangler.jsonc`, workflow on `wrangler deploy` (this commit range).
2. Read the Pages project's env names, read-only: `GET /accounts/<id>/pages/projects/cmdr-analytics-dashboard`,
   `.deployment_configs.production.env_vars`. Dropped `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID` (no code reads
   them); moved the plain values to `vars`.
3. Checked each sops value against its API before copying it (admin token on `/admin/active-installs`, Paddle
   `/products`, PostHog `/api/projects/136072/`, Umami `/api/auth/login`), then `wrangler secret put` from stdin.
   `GITHUB_TOKEN` had no sops copy, so a new fine-grained token went into sops as `DASHBOARD_GITHUB_TOKEN`.
4. First deploy with no route and a temporary `workers.dev` alias (edit the generated
   `.svelte-kit/cloudflare/worker/wrangler.json`: drop `routes`, set `workers_dev: true`; then `wrangler deploy`).
   Verified: every page and `/api/report` answer 403 (the JWT gate, also with a spoofed email header and a bogus JWT),
   static assets 200. Then turned the alias off (`POST /accounts/<id>/workers/scripts/<name>/subdomain`,
   `{"enabled":false,"previews_enabled":false}`).
5. Cutover: removed the `analdash` CNAME (to `pages.dev`) from infra `cloudflare/getcmdr.com.tf` and applied (infra
   commit `0861255`), removed the Pages project's custom domain (`DELETE .../pages/projects/<name>/domains/<host>`),
   then deployed with the route so wrangler created the custom domain and its DNS record. Verified: every path, static
   assets included, answers an unauthenticated request with a 302 to the Access login; the agent service token
   (`CF_ACCESS_CLIENT_ID_*` in sops) gets a full `/api/report`; `workers.dev` answers 404.
   - Gotcha: the first deploy's worker-backed sources all answered 522. A Worker's `fetch` to another Worker's route on
     the same zone (`api.getcmdr.com`) skips that route; `compatibility_flags: ["global_fetch_strictly_public"]` fixed
     it.
6. Deleted the Pages project. Cloudflare refuses to delete a project with many deployments (error 8000076), so first
   `DELETE .../deployments/<id>?force=true` for each (157 here).

## Color coding

One color means one property everywhere it appears (metric dots, chart strokes and fills), so a reader can carry the
association from one section to the next:

- Gold (`#ffc206`): getcmdr.com / getcmdr/cmdr, the primary product.
- Purple (`#a78bfa`): vdavid/mtp-rs, the library repo.
- Autumn green (`#8faa3b`): veszelovszki.com, the personal site.
- Cyan (`#22d3ee`): getprvw.com, the Prvw product site.
- Blue (`#4a90e2`): Homebrew as an install channel. Grey (`#6b6b73`): an unknown value in a breakdown. The trend charts'
  single-series metrics are all getcmdr.com, so gold; "direct" installs are the getcmdr.com DMG, so gold too. The
  gold/blue/grey stack passes the dataviz validator's CVD and normal-vision checks on the dark surface; it fails its
  lightness-band and chroma checks on purpose (gold is the house color, grey means "no identity").
- Countries: eight fixed colors in `#lib/country-colors.ts` (`countryColor(code)`), assigned once to the 90-day top
  eight and never reshuffled by rank; every other country, and "Other", is the grey. The file's header carries the
  validator run and the near-pair caveat. Add a color deliberately when an uncolored country climbs into the top 20.
- Versions: color follows recency, in `#lib/version-colors.ts` (`versionColors(versions)`): the eight newest versions in
  view (each distinct version string is a step, patches included) get eight strong validated colors, newest first, and
  every older version its own step on one muted mauve-to-plum ramp that fades with age. A pure function of the version
  and the versions in view, so a dataset always draws the same, but every color moves one step when a release ships
  (David's call, #1217: telling the recent versions apart beats a color that never moves). Gold, Homebrew blue, the
  unknown grey, and gold-reading ochres and olives are never a version. The rollout chart (`ReleaseRolloutSection`)
  draws every version in view as its own layer (no "Older" bucket, no folding), legend and tooltip newest first, older
  versions' legend labels muted. The file's header carries the validator run.
- Breakdown and referrer pies: four hues of their own plus two greys, in `#lib/pie-slices.ts` (§ "Acquisition trends").
  Each referrer card's dot beside the site name wears that site's color.
- Status bands (`COLOR_BAND`): the app's success / warning / danger tokens, only as faint backgrounds behind rate
  charts.

## Acquisition trends

The top of `/` answers "is each funnel step getting better?" with one row per metric: visitors, visitor → click,
download clicks, click → install, new installs, and the bot meter (server downloads ÷ new installs; a spike means a
scraper changed). The D7 and D28 cohort rows use the same rows and rules but live on `/product`
(`RetentionCohortsSection`), David's call 2026-11-17: retention is a product question; the `/` country table keeps its
pooled D7/D28 columns. The charts show the window in view (the picker's 7/30/90 days plus today, or a stepped-back one,
§ "Selection state"), sliced by date out of the funnel's rows; the stats grids stay on fixed 90/30/7 columns ending
today.

- **Today is a partial UTC day**: drawn faded, given no rolling point, and excluded from every stat, which all take an
  exclusive `end` day.
- **Every rate is a ratio of sums** (Σ clicks ÷ Σ visitors), in the stats, the 7-day rolling line, and the country
  table. An average of daily ratios lets a one-visitor 100% day weigh as much as a busy one. The median is the one
  per-day rate stat, by definition. A rate's "vs. previous" is the difference in percentage points; a count's is
  relative.
- **The stats grid is one shape everywhere** (`StatsGrid`): 90/30/7 complete days × average, median, weekday and weekend
  averages, and change vs. the previous same-length window. A window the data doesn't fully cover is a dash: that's why
  we fetch 181 days, and why the 90d change is a dash against a worker capped at 90.
- **A change's color follows what it prints.** Every change formatter in `#lib/format.ts` is a `ChangeFormat` that
  exposes its rounded value, and `changeTone` colors from that, so a "±0%" stays neutral whatever its raw sign
  (regression: a +0.3% change printed "±0%" in green). `StatsGrid`, `StatTile`, and the money and feature-usage changes
  all go through it.
- **Retention windows count final cohorts.** A cohort is final for D7 at eight days old and for D28 at 29 (the
  api-server's definition, `apps/api-server/src/admin/DETAILS.md` § "Per-day funnel"), so the D7 stats anchor at
  `today - 7` (`d7End`) and the D28 ones at `today - 28` (`d28End`), and "7d" means the seven newest final cohorts.
  Young cohorts draw grey points: `retentionSoFar` for D7 ("D3 so far"), `d28SoFar` for cohorts 8–28 days old.
- **Click → install leaves Homebrew out** once the channel split exists: (direct + unknown) ÷ clicks, because Homebrew
  installs never click the button. Unknown stays in: it's builds too old to report a channel, nearly all DMGs, and
  counting only `direct` read 0% for every day before the builds that report it. Days without the split use all
  installs.
- **Bands** (`rateBands` in `#lib/acquisition-series.ts`) tint the rate charts faint red / yellow / green behind the
  data, named in the legend in words so the meaning never rides on color alone. The bot meter has none on purpose.
- **Compatible with an older worker.** Every new `FunnelDay` field is optional and maps to `null` when absent, so the
  section says "Not available yet" in place of zeros. An older worker refuses `?days=181` (400): the source retries at
  90 days, on a 400 alone, since a 500 there usually means an overloaded D1. Without `byCountry`, a country view's
  worker rows say "Not available yet for one country" (`countries.worker: false`) rather than show global numbers as one
  country's.
- **Country switching is client-side.** `funnel.ts` loads the totals plus a sparse per-country slice for the top 20
  countries by 90-day Umami visitors (worker installs when Umami is down) in one cached fetch: the worker's per-day
  `byCountry`, and per country one `/pageviews?country=` and one `/events/series?country=` (18 Umami calls with the
  totals and the ranking). The chips are buttons; `#lib/acquisition-by-country.ts` (`rowsForCountry`) derives the rows
  in the browser and the page updates `?country=` with a shallow `goto`, so a reload or a shared link lands on the same
  view. ❌ `page.url` doesn't follow a shallow navigation, so code that rebuilds the URL (the picker, `countryHref`)
  reads `window.location`. A `?country=` outside the top 20 (a link from the country table) is a normal load: the server
  adds that country's slices (`countries.extra`, cached on its own).
- **Chips**: "All" first, then the top 20 (plus `extra`) ranked by visitors over the window in view, each reading "dot,
  name (code) - visitors" (David's format, 2026-11-11). `countryChips` sums the slices' visitors over `viewWindow`, so
  the order and counts follow the picker and ‹ ›, while the set stays the 90-day top 20. Without per-country Umami the
  chips keep the 90-day order and show no count.
- **Country stacks.** For all countries, visitors and clicks stack the top 20 plus grey "Other" (total minus their sum,
  so a stack always sums to the day's total; `stackByCountry`). A country segment shorter than 4px (`foldBelowPx`) draws
  as part of "Other" that day (its channel's "Other" in the split bar), so a bar holds only readable slices; the tooltip
  still lists every country with a count that day (`foldedColumn`, David's call 2026-11-10). New installs draw a split
  bar: the left half stacks by channel, the right half by channel group first and country within it (`installSplit`), so
  the channel boundaries line up across both halves. A country's Homebrew segment is a lighter tint of its color
  (`homebrewTint`), its unknown-channel segment that tint striped. Per-country installs count only installs whose first
  beat carried a country, so "Other" also holds the ones with none. Filtered to one country, every chart is a single
  series in that country's color.
- **The stack tooltip's breakdown** (`breakdownRows` in `#lib/daily-chart.ts`, fed by `countryStackEntries` and
  `installCountryEntries`): the day's total first, then one row per country with its dot, a magnitude bar, the count,
  and its share of the day, in aligned columns (one CSS grid in `DailyChart.svelte`). Countries at zero that day drop
  out, the rest sort by count, largest first, and "Other" always sorts last (a bucket, not a country). Each bar is
  linear, scaled to the day's largest row, in the country's own color. New installs' country rows split their bar into
  the chart's direct / Homebrew / unknown segments and name the split in a muted aside; the channel rows above keep the
  stack's order. Decision/Why: the bar over count-scale coloring, because the log scale's rainbow fights the country
  dots and compares magnitudes within one day poorly.
- **Plain SVG over uPlot** for these charts: discrete days, an exact number on each column where it fits, a faded today,
  and an exact-values tooltip. The chart is a `role="slider"` over days: arrow keys walk them and each day's readout is
  the `aria-valuetext`.
- Each metric's methodology lives in its (i) popover, written as a glanceable stack: a gist `<p>` first (drawn
  brighter), then a `<ul>` of how to read it and its caveats, and a `Source:` line last (`<span class="info-label">`).
  `InfoPopover.svelte` spaces the blocks and bullets the lists; a popover that's data (like the pies' `breakdowns`)
  carries a top-level snippet.
- **Download breakdown pies** (Channels, Download referrers, Downloads by client), in one row of three 1/3 cards under
  the clicks chart (one column below `md`). They sum the funnel rows' per-day maps over the charts' window, so the
  country filter re-slices in the browser with no new fetch: `rowsForCountry` fills the three maps from the slice's
  `downloadsByRef` / `downloadsByReferer` / `downloadsByUaFamily`. The worker sends those sparse (non-zero entries only,
  absent on a day with no downloads, `apps/api-server/src/admin/DETAILS.md` § "Per-day funnel"), so an absent one is a
  real empty day once `countries.breakdowns` says the worker splits them at all; without it, a country view says "Not
  available yet for one country".
  - `foldSlices` (`#lib/pie-slices.ts`) ranks the slices, names at most four colored ones at 3% or more, and folds the
    rest into "Other" (a lone would-be fold stays named). Neutral keys (`(none)`, `unknown`) wear the unknown grey and
    don't use a hue; "Other" is a lighter grey (`COLOR_PIE_OTHER`) so the two read apart.
  - Colors follow the key (FNV-1a hash to a slot, collisions probed in alphabetical key order), never the rank. Four
    hues, because the slices' neighbors change with the counts, so the palette must pass the dataviz validator's
    all-pairs check, and no fifth hue does against these four (validator run in the file header).
  - `DonutChart.svelte`: a ring with the total inside and a legend of every slice's count and share (the table view).
    Hover, focus, or tap a slice for its tooltip; a tap or Enter pins it; "Other"'s lists what folded in.

## Awareness referrer pies

- **Window**: the picker's 7/30/90 days ending now, like the rest of the Awareness section (§ "Selection state"); a
  stepped-back `?end=` doesn't move them.
- **What a slice counts**: visitors, not views. Umami's `metrics?type=referrer` counts distinct visitors per referrer
  domain and leaves out visitors with no referrer (getcmdr.com, 30 days: google.com 218, and `stats?referrer=google.com`
  answered 218 visitors, 265 views; the rows summed to 548 of 1,190 visitors; Umami v3, curl, 2026-11-11). So the ring's
  middle reads "visitors", the line above it says how many of the site's visitors came from another site, and the big
  number beside the site name is its page views (with change vs. the previous window when there was one).
- `referrerSlices` (`#lib/referrer-slices.ts`) runs the rows through `foldSlices`, so the pies fold, color, and keep a
  lone would-be fold named like the breakdown pies (§ "Acquisition trends"). An empty referrer, should Umami ever send
  one, is a neutral "(direct)" slice.
- **A site's host variants merge into one slice**: `www.`, `m.`, `l.`, `lm.`, and `mobile.` strip off (`m.facebook.com`,
  `l.facebook.com`, and `facebook.com` are one "facebook.com"), unless that would leave a single label (`m.com`). The
  slice's tooltip lists the hosts it combines (`members`). Umami counts distinct visitors per host, so one visitor who
  arrived through two hosts counts twice in the merged slice; rare enough to ignore.
- **Layout**: Awareness spans the page (Interest and Download share the row below it), because three 1/3 pie cards don't
  fit inside a 1/3 column.

## The country map and table

`CountryFunnelSection` shows a world map of visitors beside the table from 2xl up, and above it (capped at `max-w-3xl`)
below that. It takes `days` (7, 30, or 90, default 30) and, for a stepped-back window, `pastWindow` for its title; the
page passes the selection's, and `fetchFunnelCountriesSource` fetches that same window, so title and numbers can't drift
apart. It covers exactly the charts' days (`windowDays`): for today's window, the range's complete days plus today
(`?days=31` for 30d), so the title's "last 30 days" means the same 30 complete days as the charts above.

- **A past window** asks the worker for `?days=N&end=` and Umami for that span. An older worker ignores `end` and would
  answer today's window, so the source keeps the worker side only when the `X-Window` header confirms the days;
  otherwise those columns are dashes ("worker unavailable"), never today's numbers under a past title.

- **The table**: Visitors, Visitor → click, Clicks, Server downloads, Click → install, Installs, D7 (pooled), D28
  (pooled). The top 20 real countries, then one "Other (N countries)" row summing the rest, then "(unknown)" on its own
  (never ranked or folded: it's the worker's no-country bucket, mostly installs). Shaping lives in
  `#lib/country-table.ts`. An "Other" column is a dash as soon as any folded country is a dash there (`sumNullable`): a
  partial sum would pass for the whole. Clicks cover every country (a country Umami answered for with no click is a real
  0), so Other's clicks are a true sum, and clicks Umami geolocated nowhere land on "(unknown)".
- **Country names** carry their `#lib/country-colors.ts` dot (the color they wear in the trend charts) and, given
  `onselectcountry`, a plain click switches the page's filter in place like a chip; a modified click keeps the link's
  full load (new tab).
- **D28 is optional end to end.** `mergeCountryRows` reads `d28Cohort`/`d28Retained` only when the worker sends them on
  at least one row; until then every D28 cell is `null` (a dash), never 0.
- **The count color scale** (`#lib/count-color-scale.ts`) colors the map fill and the four count columns (as a tinted
  chip behind primary ink, so the number keeps full contrast; rates stay plain). Zero is a hueless gray; from 1 the hue
  walks red → orange → yellow → green → cyan → blue → purple, linearly in log10, reaching purple at
  `COUNT_SCALE_PURPLE_AT` and clamping above it.
  - Decision/Why fixed, not data-driven: David is learning that purple means 1,000, and an auto-scaled map would quietly
    change what every color means. When any visitor count passes the constant, the section shows a yellow callout asking
    an agent to raise it tenfold; that's the only way it changes.
  - Each anchor has its own OKLCH lightness and chroma, so yellow reads as yellow and red doesn't turn salmon; the tests
    pin every color at 4.5:1 or better on the surface. It's a rainbow by request, so it fails the dataviz validator's
    CVD check (blue ↔ purple under deutan): the legend, the tooltip, and the numbers in the table are the secondary
    encoding.
- **The map** (`src/lib/components/WorldMap.svelte`, geometry in `#lib/world-map-shapes.ts`): `visionscarto-world-atlas`
  110m TopoJSON (the maintained successor of the archived `world-atlas`, with Kosovo and topology fixes),
  `topojson-client` to decode it, and `d3-geo`'s Equal Earth projection (equal-area, so Russia doesn't overstate its
  count). All three load by dynamic import on mount and project once per page (about 49 KB gzipped for the atlas plus
  the geo chunk), so they stay out of the first paint. Antarctica is dropped.
- **ISO-2 → map ids** (`#lib/country-geo.ts`): the atlas keys features by ISO-3166 numeric (zero-padded strings, like
  `'004'`), plus negative ids for N. Cyprus (-1), Kosovo (-2), and Somaliland (-3). The table was generated once from
  the ISO-3166 list joined with the atlas, and `country-geo.test.ts` pins it against the atlas file (every feature
  round-trips). `XK` maps to Kosovo; `CY` and `SO` each fill two shapes, because geolocation reports those areas as CY
  and SO. A country the 110m map has no shape for (Singapore, Hong Kong, Malta) is listed under the map as "Too small
  for the map".
- **Map interaction**: hover (mouse only), focus, or tap shows the tooltip with every table number for that country; a
  tap or Enter/Space pins it, and a second tap, Escape, or a tap elsewhere closes it. Only countries with a row are
  focusable, so Tab walks the data. A country with no row is a real 0 when Umami answered, and a darker "No data" fill
  when it didn't.

## Write `{#if source.ok}`, never `{#if !source.ok}`

Every section renders a `SourceResult<T>`, which is a discriminated union on `ok`. Put the happy path in the `{#if}`
branch and the error state in `{:else}`:

```svelte
{#if source.ok}
  {@const data = source.data}
  ...
{:else}
  <ErrorState message={source.error} />
{/if}
```

Inverted, `svelte-eslint-parser` narrows the union correctly inside `{#if !source.ok}` but loses the negated narrowing
in the `{:else}`, so `source.data` resolves to an error type and every read off it cascades into
`@typescript-eslint/no-unsafe-member-access`. The two forms are behavior-identical, so this costs nothing. It's worth
knowing because the failure looks like "the props are untyped" and invites a bogus fix (an `any`, or a type assertion);
flipping the branch is the actual fix. Six sections were written inverted, and flipping them cleared about 200 of the
270 lint errors the app had when ESLint was introduced.

## Tooling

The dashboard is a first-class app in the Go check runner (`pnpm check dashboard`); the per-check rationale and what it
deliberately omits live in `scripts/check/checks/DETAILS.md` § "Apps and check counts".

What's specific to this app's configs:

- **ESLint** (`eslint.config.js`) mirrors the api-server's `strictTypeChecked` base plus the desktop app's Svelte parser
  blocks. Type-aware rules need `$app/tsconfig` (generated into `node_modules/$app/`), which `tsconfig.json` extends, so
  `svelte-kit sync` has to run first; the `dashboard-eslint` check hard-fails when it's missing rather than let the
  rules quietly no-op. It also carries the website's `eslint-plugin-better-tailwindcss` rule set (`src/app.css` as the
  entry point); the rationale per rule is in `apps/website/DETAILS.md` § Tailwind class hygiene.
- **svelte-check has its own tsconfig** (`tsconfig.svelte-check.json`): it runs on tsrs through a content mapper and
  leaves out `src/eslint-svelte-imports.d.ts`, ESLint's own `.svelte` typing. Why: `scripts/check/checks/DETAILS.md` §
  "svelte-check runs on TS 7 with a TS 6 backstop".
- Config files (`vite.config.ts`, `vitest.config.ts`) lint with `disableTypeChecked`. `vitest.config.ts` sits outside
  the tsconfig include list, and adding them to the TS project purely to satisfy the linter would be the tail wagging
  the dog.
- **Component props are typed, not inferred.** Route pages annotate with `PageProps` / `LayoutProps` from `./$types`;
  reusable components declare an explicit `interface Props`. Cross-boundary type imports (`import type` from
  `#lib/server/...`) are safe and expected: only a _runtime_ value import would pull server code into the browser
  bundle.
- **Stylelint** (`.stylelintrc.mjs`) is deliberately lighter than desktop's. Tailwind v4 supplies the utilities, so
  there's no design-token ladder to police here; the config's real job is allowing Tailwind's CSS-first at-rules
  (`@theme` and friends, which `stylelint-config-standard` would reject as unknown) while keeping the actual-mistake
  rules. `postcss-html` is scoped to `**/*.svelte` so `app.css` gets linted as CSS; the check's coverage probe guards
  that (`apps/desktop/src/DETAILS.md` § Stylelint covers the global sheets too).
- **knip** (`knip.json`) treats SvelteKit's `+page` / `+layout` / `+server` files and `hooks.server.ts` as entry points.
  Without that it reports every route as unused, since nothing imports them by name.

## Auth

Two layers, and both are load-bearing.

1. **Cloudflare Access** on `analdash.getcmdr.com` runs the login flow (team domain `getcmdr.cloudflareaccess.com`, app
   "Cmdr analytics dashboard"). It's what makes the dashboard usable without any login UI in the app.
2. **`src/hooks.server.ts` verifies the Access JWT** on every server-handled request, via
   `src/lib/server/access-jwt.ts`, and answers 403 when it doesn't check out.

**Why the second layer.** Access binds to a _hostname_, not to a Worker. Any other hostname of the Worker (a
`*.workers.dev` subdomain or a preview URL) serves the identical code and never passes through Access, so an Access-only
setup leaves every page, form action, and `/api/report` open to anyone who finds the alias. Both are off in
`cloudflare.config.ts` today; on Pages, the always-on `pages.dev` alias was exactly that hole. Edge config can't be the
only gate; an in-app check covers all hostnames and all routes at once.

**How the verification works.** Read the token from the `cf-access-jwt-assertion` header, or the `CF_Authorization`
cookie on browser navigations. Pin `alg` to RS256 _before_ touching the signature (this is what defeats `alg: none` and
HS256-over-the-public-key confusion), resolve the `kid` against Cloudflare's published JWKS at
`https://getcmdr.cloudflareaccess.com/cdn-cgi/access/certs`, verify the RSASSA-PKCS1-v1_5 signature with WebCrypto, then
check `iss`, `aud`, `exp`, and `nbf` (60s clock skew). Keys are cached for an hour; an unrecognized `kid` triggers
exactly one refetch, so a Cloudflare key rotation doesn't lock everyone out and a bogus `kid` can't drive unbounded
fetches at the certs endpoint.

**Two kinds of caller, one gate.** Access mints a user token on a browser login and a service token for the
`CF-Access-Client-Id` / `CF-Access-Client-Secret` pair the agent-readable `/api/report` recipe uses (see
`docs/tooling/analytics-dashboard.md`). Both are signed by the same keys and go through the identical checks; only the
last step differs, mapping a verified payload to an identity. A machine token has no `email` claim at all and an empty
`sub`, and is named by `common_name`, so `verifyAccessJwt` returns a discriminated union:
`{ kind: 'user', email, sub } | { kind: 'service', commonName }`, landing on `event.locals.identity`. The union is the
point: a bare email string would have to be empty or synthetic for a machine, and a route wanting a real person could
then read it as one by accident.

❌ **`type` cannot discriminate the two.** Access stamps `type: 'app'` on _every_ application token, a browser login
included; `type: 'org'` is the team-wide session token, which never reaches an application. `common_name` is the only
claim unique to a service token, so `identityFromPayload` tests it first (a machine that somehow also carried an `email`
still reads as a machine), then falls through to `email` for a person. That mapping step is the last place a payload can
still be rejected, so it fails closed both ways: a token with neither claim is refused. Claim shapes verified against
Cloudflare's own payload examples (`developers.cloudflare.com` application-token reference, 2026-09-08); branching on
`type` instead 403'd every browser login while service tokens sailed through, which is exactly the asymmetry to watch
for if this ever regresses.

**Constants, not env vars.** The team domain and audience tag live in `access-jwt.ts` as constants. Both are public (the
audience tag appears in Access's own login-redirect URL), and a missing env var would fail _open_ on a deploy slip,
which is the one direction an auth gate must never fail. Reading the audience from config would trade a real risk for no
benefit.

**Local dev.** The gate is skipped under `import.meta.env.DEV`, which Vite inlines at build time, so the deployed bundle
contains no bypass branch at all (verifiable: the compiled `handle` in
`.svelte-kit/output/server/entries/hooks.server.js` has a bare block where the condition was). `pnpm dev:dashboard`
works with no token. `vite preview` serves the built bundle, so it enforces the gate and needs a real Access token.

**No hand-rolled crypto beyond this.** Verification is ~60 lines of WebCrypto against a pinned algorithm, which is what
Cloudflare's own guidance describes. `src/lib/server/access-jwt.test.ts` covers the attack cases directly: `alg: none`,
HS256 confusion, foreign signing key, tampered payload, wrong audience, wrong issuer, expired, not-yet-valid, malformed,
and certs-endpoint failure (must reject, never fail open). The service-token path carries the same set: a self-minted
`common_name` payload spliced onto a real signature, an unsigned one, and one minted for another Access application all
have to be refused, or the machine path would be a way around the gate rather than a way through it. Both kinds also
have a happy-path test carrying the real `type: 'app'` stamp, so the discriminator can't quietly regress to `type`.

## Key decisions

- **Metrics organized by acquisition stage, not as a cohort funnel.** Tracking is cookieless and anonymous, so there's
  no way to follow an individual from blog visit to download to payment. Stages show independent aggregate numbers.
- **The `/api/report` "Daily funnel" lines stages up per UTC day** (last 30 days, newest first, today partial),
  independent of the picker, to answer "what happened on day Y across the whole path"; the page shows the same days as
  trend charts. It's NOT a true cohort funnel across columns (still no cross-site identity); each column is its own
  per-day aggregate. Clicks won't equal server downloads (clicks are in-browser; server downloads also include Homebrew,
  direct links, GitHub-page traffic, bots filtered imperfectly). D7 needs a cohort ≥8 days old that had installs, so
  recent/empty days show a dash. The api-server owns the funnel contract and the D7 definition
  (`apps/api-server/src/admin/DETAILS.md` § "Per-day funnel").
- **Time selection is three windows, `7d` / `30d` / `90d`, carried in `?range=`, plus `?end=` to step back.** The trend
  charts answer "how was a given day", so a single-day or today-only selection (and its custom-date input) went away;
  the windows every source answers natively are what's left. Stepping back covers only the funnel sections, whose
  sources take a window (§ "Selection state").
- **Every number states its caveats, because an opaque analytics number is worse than none.** On `/`'s Awareness,
  Interest, and Download sections they're a "what insight + how reliable" blurb (`SectionDescription`) plus per-chart
  `Methodology` notes; on `/product` and in the trend rows they're (i) popovers (a gist, bullets, then `Source:`), so
  the page reads as numbers first. They state real caveats (Umami under/double-counts; clicks vs server downloads
  differ; the heartbeat misses opt-outs; D7 needs old cohorts; Paddle has minor webhook lag; all days UTC).
- **The Product page's actives come from the heartbeat, read on complete days** (the nightly rollup,
  `COUNT(DISTINCT anal_id)` per day plus rolling WAU/MAU), never from summed update checks, which multiplied a ~10/day
  figure into a wildly inflated total. The reach is context, never the number (David's call 2026-11-17, § "Active
  installs: real numbers, reach as context"). Same call: D7/D28 moved to `/product`, the rollout chart reads the
  heartbeat with no "Older" bucket, the onboarding funnel ships now, and Paddle's subscriptions fetch and churn went
  (nothing renewal-based is on the page).
- **Engagement is app hours, never a beat count.** The heartbeat reports `appHours` per day,
  `SUM(COALESCE(uptime_seconds, 3600)) / 3600`: each beat reports the runtime it covers, and a beat from a build too old
  to report it counts as an hour (those beat hourly), so old and new rows form one series. The "Hours per active day"
  tile, the usage chart, and the report show `Σ appHours ÷ Σ dau` over complete days. ❌ Don't go back to counting
  beats: the app beats every three hours now, and a row count measures that cadence rather than use.
- **"New installs" (Download, on `/`) and the release rollout (on `/product`) count two distinct populations, never
  merged.** A DMG download (`downloads` table) is a fresh acquisition; the rollout stacks the heartbeat's installs by
  the highest version each ran that day, so it's the same population as the actives above it (an earlier update-check
  version chart answered for a different, update-consent population). In-app auto-updates fetch from GitHub and never
  hit the download endpoint. New-installs bars stack by source using the deduped same-day-distinct count
  (`uniqueDownloads`).
- ❌ **Gotcha: "new installs" names two different numbers, and the Download one is ~10x the truth.** The Download
  section's "New installs (deduped)" is `uniqueDownloads`: DMG requests deduplicated to distinct daily-hashed IPs. The
  Daily funnel's `newInstalls` is install ids whose first-ever heartbeat landed that day, so it counts people who
  actually launched the app. Measured 2026-09-08 over 30 days: 1,855 vs ~110/month, because most download requests are
  mirrors, scrapers, and bots that the UA filter doesn't catch (43% of them arrive with no `ref` and no referer).
  **Quote the funnel number for anything that matters, and never let the Download figure stand in for adoption.** It has
  already misled an agent into reporting a 10x-inflated user count. Renaming the Download label to something like
  "distinct downloaders" is a pending fix.
- **"Feedback & errors" reads the app's own stores via two worker admin endpoints** (`/admin/feedback` from D1,
  `/admin/error-reports` from R2 `list` with `customMetadata`), not Discord (the `#feedback`/`#error-reports` channels
  are private and denied to the community bot). The row types and pure aggregation helpers live in
  `#lib/feedback-and-errors.ts` (client-safe) so the page, the report endpoint, and tests share one copy. The
  agent-facing local digest (`/feedback-and-error-digest-from-app`) reads the same stores; see
  `docs/tooling/feedback-and-error-digest.md`.
- **"Awaiting reply" means a reply-to email AND no `answeredAt`, however old** (`isAwaitingReply`, over the `range=all`
  feedback, so the picker never hides an unanswered message). David replies from his own mailbox and then closes the
  feedback's board card or takes `needs-reply` off; the api-server's three-hour cron copies that onto
  `feedback.answered_at` (`apps/api-server/DETAILS.md` § Feedback replies), so the count follows the board, up to three
  hours behind, and the page is read-only. ❌ No "Mark answered" button: one existed, went unused, and the count read 14
  while the truth was zero. The (i) says it follows the board. The `/api/report` text shows the same count and tags
  answered rows `answered YYYY-MM-DD`. Feedback skips the cache so no cache lag stacks on the cron's; the error-report
  half still caches.
- **A feedback message sent with logs shows their `ERR-XXXXX`** (`errorReportId`, from `feedback.error_report_id`). On
  the page it links to that row of "Recent error reports" (`#ERR-XXXXX`, highlighted via `:target`) when the row is
  among the 15 shown; otherwise it's selectable text, since the dashboard has no per-report view (the bundle's contents
  stay in R2 and the local digest). `/api/report` tags the line `[logs: ERR-XXXXX]`.
- **PostHog uses the HogQL query API** (`/api/projects/{id}/query/`), not the legacy Trends API (`/insights/trend/`),
  which returns "Legacy insight endpoints are not available" for newer accounts.
- **Umami metrics use `type=path`** (not `type=url`): `url` and `page` return 400, but `path`, `referrer`, `event`, and
  `country` work.
- **uPlot for charts** (~45 KB, fast canvas, simple API, no wrapper). **Dark mode only** (internal tool, always on a
  laptop).
- **Split across pages under a shared layout, not one long scroll:** the single page grew too dense; grouping by stage
  keeps each route readable and lets each page fetch only what it renders. Selection stays shared (resolved in the
  layout, carried in the URL). See § "Multi-page structure".
