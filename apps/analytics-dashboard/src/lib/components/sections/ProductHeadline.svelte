<!--
  Product § headline: seven tiles, each against the picker's N days. The heartbeat ones read the last day the
  nightly rollup counted, D7 the newest final cohorts.
  Every number comes from `#lib/product-stats.ts`; this only picks inputs and formats. A source that failed
  reads "Couldn't load", one the rollup hasn't filled yet reads "Not available yet".
-->
<script lang="ts">
    import type { SourceResult } from '#lib/server/types.js'
    import type { ActiveInstallsData } from '#lib/server/sources/active-installs.js'
    import type { FunnelData } from '#lib/server/sources/funnel.js'
    import type { PaddleData } from '#lib/server/sources/paddle.js'
    import type { CloudflareData } from '#lib/server/sources/cloudflare.js'
    import {
        analyticsOnTile,
        d7Tile,
        hoursPerActiveDayTile,
        mauTile,
        payingShareTile,
        stickinessTile,
        wauTile,
        type Tile,
    } from '#lib/product-stats.js'
    import type { ChangeFormat } from '#lib/format.js'
    import { changeTone, formatAverage, formatNumber, formatPercent, formatPointChange, formatRelativeChange } from '#lib/format.js'
    import RollupFreshness from '../RollupFreshness.svelte'
    import StatTile from '../StatTile.svelte'

    interface Props {
        activeInstalls: SourceResult<ActiveInstallsData | null>
        funnel: SourceResult<FunnelData>
        paddle: SourceResult<PaddleData>
        /** The update-check reach, the "Analytics on" tile's denominator. */
        cloudflare: SourceResult<CloudflareData>
        /** The picker's range in days: every tile's comparison. */
        n: number
        todayIso: string
        /** The day after the last one the rollup counted: the heartbeat tiles' exclusive end. */
        activesToday: string
    }

    const { activeInstalls, funnel, paddle, cloudflare, n, todayIso, activesToday }: Props = $props()

    const couldntLoad = "Couldn't load"
    const notYet = 'Not available yet'

    const days = $derived(activeInstalls.ok ? (activeInstalls.data?.days ?? null) : null)
    /** Why the heartbeat tiles can't draw, or null when they can. */
    const activesReason = $derived(!activeInstalls.ok ? couldntLoad : activeInstalls.data === null ? notYet : null)
    const funnelRows = $derived(funnel.ok && funnel.data.workerStatus !== 'unavailable' ? funnel.data.rows : null)

    const tiles = $derived({
        wau: days ? wauTile(days, n, activesToday) : null,
        mau: days ? mauTile(days, n, activesToday) : null,
        stickiness: days ? stickinessTile(days, n, activesToday) : null,
        hours: days ? hoursPerActiveDayTile(days, n, activesToday) : null,
        d7: d7Tile(funnelRows, n, todayIso),
        paying: days && paddle.ok ? payingShareTile(paddle.data.allTransactions, days, n, activesToday) : null,
        analyticsOn: days && cloudflare.ok ? analyticsOnTile(days, cloudflare.data.updateActivity, n, activesToday) : null,
    })

    function show(tile: Tile | null, format: (v: number) => string, formatChange: ChangeFormat) {
        return {
            value: tile?.value == null ? null : format(tile.value),
            change: tile?.change == null ? null : formatChange(tile.change),
            tone: changeTone(tile?.change ?? null, formatChange),
        }
    }

    const earlier = $derived(`vs. ${String(n)} days earlier`)
    const previous = $derived(`vs. previous ${String(n)} days`)
</script>

<section class="rounded-xl border border-border bg-surface p-4 sm:p-6">
    {#if activeInstalls.ok && activeInstalls.data}
        <RollupFreshness rollup={activeInstalls.data.rollup} />
    {/if}
    <div class="grid grid-cols-2 gap-3 md:grid-cols-4 xl:grid-cols-7">
        <StatTile label="Weekly active" {...show(tiles.wau, formatNumber, formatRelativeChange)} comparison={earlier} unavailable={activesReason}>
            {#snippet info()}
                <p>Installs that sent a heartbeat in the seven days ending on the last day counted.</p>
                <ul>
                    <li>Compared with the same count {n} days earlier.</li>
                    <li>Counts installs with usage stats on; an install that opted out sends nothing.</li>
                    <li>The last week can still hold a few synthetic installs the weekly sweep removes later.</li>
                </ul>
                <p><span class="info-label">Source:</span> the app's heartbeat, via the api-server.</p>
            {/snippet}
        </StatTile>
        <StatTile label="Monthly active" {...show(tiles.mau, formatNumber, formatRelativeChange)} comparison={earlier} unavailable={activesReason}>
            {#snippet info()}
                <p>Installs that sent a heartbeat in the 28 days ending on the last day counted.</p>
                <ul>
                    <li>28 days is four whole weeks, so the weekday mix never shifts it.</li>
                    <li>Compared with the same count {n} days earlier.</li>
                </ul>
                <p><span class="info-label">Source:</span> the app's heartbeat, via the api-server.</p>
            {/snippet}
        </StatTile>
        <StatTile label="Stickiness" {...show(tiles.stickiness, formatPercent, formatPointChange)} comparison={previous} unavailable={activesReason}>
            {#snippet info()}
                <p>How many of the month's installs show up on an average day.</p>
                <ul>
                    <li>Daily active ÷ monthly active, pooled over the last {n} complete days (Σ DAU ÷ Σ MAU).</li>
                    <li>Compared with the {n} days before, in percentage points.</li>
                </ul>
                <p><span class="info-label">Source:</span> the app's heartbeat, via the api-server.</p>
            {/snippet}
        </StatTile>
        <StatTile
            label="Hours per active day"
            {...show(tiles.hours, (v) => `${formatAverage(v)} h`, formatRelativeChange)}
            comparison={previous}
            unavailable={activesReason}
        >
            {#snippet info()}
                <p>How long Cmdr runs on a day an install uses it.</p>
                <ul>
                    <li>All app hours ÷ all daily actives over the last {n} complete days.</li>
                    <li>A beat from a build too old to report its runtime counts as an hour.</li>
                </ul>
                <p><span class="info-label">Source:</span> the app's heartbeat, via the api-server.</p>
            {/snippet}
        </StatTile>
        <StatTile
            label="D7 retention"
            {...show(tiles.d7, formatPercent, formatPointChange)}
            comparison="vs. previous {n} cohorts"
            unavailable={funnelRows === null ? couldntLoad : null}
        >
            {#snippet info()}
                <p>The share of new installs still sending heartbeats on their 7th day.</p>
                <ul>
                    <li>Pooled over the {n} newest cohorts old enough to have a D7 (eight days and up).</li>
                    <li>Compared with the {n} cohorts before, in percentage points.</li>
                </ul>
                <p><span class="info-label">Source:</span> the api-server's funnel.</p>
            {/snippet}
        </StatTile>
        <StatTile
            label="Paying share"
            {...show(tiles.paying, formatPercent, formatPointChange)}
            comparison={earlier}
            unavailable={!paddle.ok ? couldntLoad : activesReason}
        >
            {#snippet info()}
                <p>Paid licenses ÷ monthly active installs, on the last day counted.</p>
                <ul>
                    <li>Paid licenses are every first purchase through that day; renewals and card updates don't count.</li>
                    <li>A trend signal, not a conversion rate: refunded purchases still count, one license can cover several Macs, and a licensed install with analytics off is paid but not in monthly active.</li>
                    <li>Compared with {n} days earlier, in percentage points.</li>
                </ul>
                <p><span class="info-label">Source:</span> Paddle and the app's heartbeat.</p>
            {/snippet}
        </StatTile>
        <StatTile
            label="Analytics on"
            {...show(tiles.analyticsOn, formatPercent, formatPointChange)}
            comparison={previous}
            unavailable={!cloudflare.ok ? couldntLoad : activesReason}
        >
            {#snippet info()}
                <p>Roughly what share of the fleet sends usage stats: daily active installs ÷ distinct addresses that checked for updates.</p>
                <ul>
                    <li>Pooled over the last {n} complete days (Σ daily active ÷ Σ addresses), against the {n} days before, in percentage points.</li>
                    <li>Addresses aren't installs. A shared office or household connection counts once, which pushes this up.</li>
                    <li>A laptop on several networks in a day, or an install that updated mid-day, counts more than once, which pushes it down.</li>
                    <li>Installs with automatic update checks off never show up, but they're too few to matter (about 3 of 541 in 2026-11).</li>
                    <li>So read it as a rough share, give or take about 10 percentage points.</li>
                </ul>
                <p><span class="info-label">Source:</span> the app's heartbeat and update checks, via the api-server.</p>
            {/snippet}
        </StatTile>
    </div>
</section>
