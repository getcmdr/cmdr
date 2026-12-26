<!--
    The dual-bar progress readout: a bytes bar and a count bar, each with its
    done/total, percent, and rate, over one time-left line shared by both.

    ONE widget serves both surfaces that show a running write operation — the
    copy/move/delete progress dialog and the operation queue's rows — so the two
    can't drift apart in what they show or how it reads. The numbers themselves
    are single-sourced elsewhere (`progress-readout.ts` for speed and ETA,
    `#lib/units` for the text); this file owns the layout only.

    Every readout cell is a FIXED-width column sized for its own worst case, so
    the bars' width follows the window and nothing shifts as digits come and go
    ("9 GB" → "10 GB", "(99%)" → "(100%)"). The time left gets its own row under
    the bars, which both keeps the bars wide and lets the estimate switch between
    "1h 8m left" and "56m 24s left" without moving anything above it.

    The rates and the time left fade out in place while the operation stands still
    (`operation-session/speed-freshness.ts` holds the rule), and back in after.

    Under them, opposite the time left, how many files (or items) are left.

    A transfer holding a file whose length shows only at its end (a single
    `.gz`) carries a `sizeEstimate`: the bar and the time left then run on the
    compressed bytes read (`bytesDone` / `bytesTotal`), and the size shown is the
    bytes WRITTEN, against an estimated total, with a line saying it's an
    estimate until it's exact. The byte rate is the compressed side's then, so it
    stays empty. Backend: `crates/cmdr-operations/src/transfer/volume/DETAILS.md`
    § "A source of unknown length".

    BOTH densities label their bars. The two densities differ only in the size of
    the bar, the gaps, and the bar's floor.
-->
<script lang="ts">
    import ProgressBar from '#lib/ui/ProgressBar.svelte'
    import Size from '#lib/ui/Size.svelte'
    import { sizeDisplayText } from '#lib/ui/size-display.js'
    import Trans from '#lib/intl/Trans.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { formatNumber } from '#lib/file-explorer/selection/selection-info-utils.js'
    import { useShortenMiddle } from '#lib/utils/shorten-middle-action.js'
    import { formatDuration, formatFilesPerSecond, seconds, type Seconds } from '#lib/units/index.js'
    import { isAllWorkDone, shownFraction } from './progress-readout'
    import { type StallNotice, type TransferWaitLine, waitingForVolumeKey } from './transfer/transfer-stall'
    import type { FadedNumbers } from './operation-session/operation-session.svelte'
    import type { SizeEstimate } from '#lib/ipc/bindings.js'

    interface Props {
        bytesDone: number
        /** Zero (unknown total) hides the bytes row; the count row always shows. */
        bytesTotal: number
        filesDone: number
        filesTotal: number
        /** The session's `bytesPerSecondDisplay`, ❌ never a rate off the raw
         *  tick: the session is what decides when there's an honest number to
         *  show. `null` leaves the cell empty. */
        bytesPerSecond?: number | null
        /** The session's `filesPerSecondDisplay`, on the same terms. */
        filesPerSecond?: number | null
        /** The session's `etaSecondsDisplay`: smoothed, and absent whenever no
         *  countdown can be believed — which a pause and an open clash are NOT,
         *  since the work left over is what the person is deciding about.
         *  ❌ Never the raw backend value. */
        etaSeconds?: Seconds | null
        /** The session's `fadedNumbers`: set while the three numbers above are away
         *  because nothing moves, and what fades out in their places. */
        faded?: FadedNumbers | null
        /** The backend's stall verdict; it displaces the countdown while set. */
        stall?: StallNotice | null
        /** A wait worth describing while bytes are on their way but none has
         *  landed, or while a volume that went away comes back (`waitLineFor`):
         *  it displaces the countdown too, and a stall outranks it. */
        waitLine?: TransferWaitLine | null
        /** The backend's `outgrewTotals`: the work outgrew the scan's count, so
         *  the totals were raised to what's done and there's no countdown. The
         *  bars hold at 99%, and the line says so in the countdown's place; a stall
         *  and a wait outrank it. */
        outgrewTotals?: boolean
        /** The backend's `sizeEstimate`: set when a file's length is unknown,
         *  so the size shown is the bytes written while the bar runs on
         *  `bytesDone` / `bytesTotal`. `null` for every ordinary transfer. */
        sizeEstimate?: SizeEstimate | null
        /** The count row's noun: trash moves items, everything else files. */
        countKind?: 'files' | 'items'
        /** The operation is over, so no bar holds back at 99% for work that's
         *  left: a file it skipped can stay uncounted for good. */
        finished?: boolean
        /** `compact` is a Transfers-window row, `comfortable` the dialog. */
        density?: 'comfortable' | 'compact'
    }

    const {
        bytesDone,
        bytesTotal,
        filesDone,
        filesTotal,
        bytesPerSecond = null,
        filesPerSecond = null,
        etaSeconds = null,
        faded = null,
        stall = null,
        waitLine = null,
        outgrewTotals = false,
        sizeEstimate = null,
        countKind = 'files',
        finished = false,
        density = 'comfortable',
    }: Props = $props()

    /** An undo's wait for a file in use takes the whole line, since it names the file. */
    const inUseText = $derived.by(() => {
        if (stall || waitLine?.kind !== 'inUse') return null
        const { name, count } = waitLine
        return name === null
            ? tString('fileOperations.transferProgress.waitingForItemsInUse', { count, countText: formatNumber(count) })
            : tString('fileOperations.transferProgress.waitingForItemInUse', { name })
    })

    /** "Open the share again" is two sentences, so it takes the whole line and wraps. */
    const openShareText = $derived(
        !stall && waitLine?.kind === 'reconnecting' && waitLine.openByHand
            ? tString(waitingForVolumeKey(true), { volume: waitLine.volumeName })
            : null,
    )

    const isCompact = $derived(density === 'compact')

    const hasBytesRow = $derived(bytesTotal > 0)
    /** Each bar's fill, which its percentage rounds from, so the two can't disagree. Both
     *  stop at 99% while bytes OR files are left, or the count was outgrown (`shownFraction`). */
    const allDone = $derived(finished || isAllWorkDone({ bytesDone, bytesTotal, filesDone, filesTotal, outgrewTotals }))
    const byteFraction = $derived(shownFraction({ done: bytesDone, total: bytesTotal, allDone }))
    const fileFraction = $derived(shownFraction({ done: filesDone, total: filesTotal, allDone }))

    /** Whether the count bar has a denominator to measure against.
     *
     *  A total of zero is the backend saying it hasn't decided yet (it's what a
     *  scanning operation reports on both axes), ❌ never "nothing to do". A
     *  fraction against it is a fraction against a number nobody has committed
     *  to, and it renders as a bar frozen at 0% beside "(0%)" on an operation
     *  that is moving. So the row keeps its count and drops the bar and the
     *  percentage until a denominator lands — the same answer the corner chip
     *  gives a scanning operation, and the same one `hasBytesRow` gives the size
     *  axis one line up. The callers' own phase gates should mean this never
     *  fires; it's here so a surface that forgets one can't invent a percentage. */
    const hasCountFraction = $derived(filesTotal > 0)

    /** `undefined` from an event that predates the field reads as none. */
    const estimate = $derived(sizeEstimate ?? null)
    /** Still an estimate: the line under the bar says so, and the total wears `~`. */
    const estimating = $derived(estimate !== null && !estimate.exact)
    /** What the size cell shows: the bytes written, against what the whole
     *  transfer writes (`null` while nothing can tell yet). */
    const shownDone = $derived(estimate?.bytesWritten ?? bytesDone)
    const shownTotal = $derived(estimate === null ? bytesTotal : estimate.bytesTotal)

    /** The three numbers as drawn: the live ones, or the ones fading out. They stay in the markup
     *  once faded, so nothing around them moves. */
    const drawn = $derived(faded ?? { bytesPerSecond, filesPerSecond, etaSeconds })

    /** A zero rate is the estimator saying nothing has moved yet, not a speed.
     *  With a size estimate the rate is the compressed bytes', ❌ never shown as
     *  the speed of the bytes written. */
    const byteRate = $derived(
        estimate === null && drawn.bytesPerSecond !== null && drawn.bytesPerSecond > 0 ? drawn.bytesPerSecond : null,
    )
    /** `null` for a rate that rounds to zero, so the cell stays empty. The
     *  "files/s" marker is catalog copy, ❌ never a literal here: the byte rate
     *  one line up composes its own marker the same way, and a hardcoded one
     *  ships English to all thirteen locales. */
    const fileRate = $derived(drawn.filesPerSecond === null ? null : formatFilesPerSecond(drawn.filesPerSecond))
    const fileRateText = $derived(
        fileRate === null
            ? null
            : tString('fileOperations.shared.fileRate', { count: fileRate.value, rateText: fileRate.text }),
    )

    /** What each bar's `aria-valuetext` says: the amount printed beside it, so a screen
     *  reader hears "1.2 GB of 3 GB", not only "40 percent". */
    const sizeValueText = $derived.by(() => {
        const doneText = sizeDisplayText(shownDone, true)
        if (shownTotal === null) {
            return tString('fileOperations.transferProgress.sizeWrittenValueText', { doneText })
        }
        const totalText = sizeDisplayText(shownTotal, true)
        return estimating
            ? tString('fileOperations.transferProgress.sizeEstimateValueText', { doneText, totalText })
            : tString('fileOperations.transferProgress.sizeProgressValueText', { doneText, totalText })
    })
    const countValueText = $derived(
        tString(
            countKind === 'items'
                ? 'fileOperations.transferProgress.itemProgressValueText'
                : 'fileOperations.transferProgress.fileProgressValueText',
            { count: filesTotal, doneText: formatNumber(filesDone), totalText: formatNumber(filesTotal) },
        ),
    )

    const countLabel = $derived(
        countKind === 'items'
            ? tString('fileOperations.transferProgress.progressItems')
            : tString('fileOperations.transferProgress.progressFiles'),
    )

    /** "1,312 files left", once there's a total to count against and while any are. */
    const leftText = $derived.by(() => {
        const left = filesTotal - filesDone
        if (!hasCountFraction || left <= 0) return null
        const key =
            countKind === 'items'
                ? 'fileOperations.transferProgress.itemsLeft'
                : 'fileOperations.transferProgress.filesLeft'
        return tString(key, { count: left, countText: formatNumber(left) })
    })

    /** The source's receive rate, when that's what the time line shows. It
     *  renders through a `<Size>` widget, so it can't be part of `timeText`. */
    const receivingRate = $derived(!stall && waitLine?.kind === 'receiving' ? waitLine.bytesPerSecond : null)

    /** A countdown we no longer believe is worse than no countdown, so a stalled
     *  transfer says how long it's been still instead, and one whose first file
     *  is still being opened says that. `null` leaves the line to the countdown. */
    const noticeText = $derived.by(() => {
        if (stall) {
            return tString('fileOperations.transferProgress.stallNotice', {
                duration: formatDuration(seconds(stall.stillForSeconds)),
            })
        }
        if (waitLine?.kind === 'reconnecting') {
            return tString(waitingForVolumeKey(false), { volume: waitLine.volumeName })
        }
        if (waitLine?.kind === 'opening') {
            return tString('fileOperations.transferProgress.openingSource', {
                duration: formatDuration(seconds(waitLine.forSeconds)),
            })
        }
        // Full bars over work that carries on (ERR-BGEKC): say why, where "0s left" was.
        return outgrewTotals ? tString('fileOperations.transferProgress.outgrewCount') : null
    })
    const etaText = $derived(
        drawn.etaSeconds === null
            ? ''
            : tString('fileOperations.transferProgress.etaRemaining', { duration: formatDuration(drawn.etaSeconds) }),
    )
    /** Faded numbers are nobody's news: a screen reader finds the cells empty, and hears nothing. */
    const hiddenWhenFaded = $derived(faded === null ? undefined : 'true')
</script>

<div class="progress-readout" class:compact={isCompact}>
    {#if hasBytesRow}
        <span class="bar-label">{tString('fileOperations.transferProgress.progressBytes')}</span>
        <ProgressBar
            value={byteFraction}
            size={isCompact ? 'sm' : 'md'}
            ariaLabel={tString('fileOperations.transferProgress.sizeProgressAria')}
            ariaValuetext={sizeValueText}
        />
        {#if shownTotal === null}
            <span class="amount"><Size bytes={shownDone} rounded /></span>
        {:else if estimating}
            <span class="amount"
                ><Size bytes={shownDone} rounded /> / <Trans
                    key="fileOperations.transferProgress.approximateSize"
                    snippets={{ size: estimatedTotalSize }}
                /></span
            >
        {:else}
            <span class="amount"><Size bytes={shownDone} rounded /> / <Size bytes={shownTotal} rounded /></span>
        {/if}
        <span class="percent">({formatNumber(Math.round(byteFraction * 100))}%)</span>
        <span class="rate" class:faded={faded !== null} aria-hidden={hiddenWhenFaded}>
            {#if byteRate !== null}<Trans key="fileOperations.shared.byteRate" snippets={{ size: byteRateSize }} />{/if}
        </span>
        {#if estimating}
            <span class="estimate-note">{tString('fileOperations.transferProgress.sizeEstimateNote')}</span>
        {/if}
    {/if}

    <span class="bar-label">{countLabel}</span>
    <!-- The bar and the percentage wait for a denominator; the cells stay so the
         five-column grid holds its shape and nothing shifts when one lands. -->
    {#if hasCountFraction}
        <ProgressBar
            value={fileFraction}
            size={isCompact ? 'sm' : 'md'}
            ariaLabel={tString('fileOperations.transferProgress.fileProgressAria')}
            ariaValuetext={countValueText}
        />
        <span class="amount">{formatNumber(filesDone)} / {formatNumber(filesTotal)}</span>
        <span class="percent">({formatNumber(Math.round(fileFraction * 100))}%)</span>
    {:else}
        <span></span>
        <span class="amount">{formatNumber(filesDone)}</span>
        <span class="percent"></span>
    {/if}
    <span class="rate" class:faded={faded !== null} aria-hidden={hiddenWhenFaded}>{fileRateText ?? ''}</span>

    <!-- Rendered even while empty (see `.eta:empty` below): the line holds its
         height so the readout doesn't grow a row, and shove everything under it
         down, the moment the estimator warms up. -->
    {#if inUseText !== null}
        <span class="in-use" use:useShortenMiddle={{ text: inUseText, tooltipWhenTruncated: true }}></span>
    {:else if openShareText !== null}
        <span class="open-share">{openShareText}</span>
    {:else}
        <span class="left">{leftText ?? ''}</span>
        <span class="time" class:stalled={stall !== null || waitLine?.kind === 'reconnecting'}
            >{#if receivingRate !== null}<Trans
                    key="fileOperations.transferProgress.sourceReceiving"
                    snippets={{ size: receivingRateSize }}
                />{:else if noticeText !== null}{noticeText}{:else}<span
                    class="eta"
                    class:faded={faded !== null}
                    aria-hidden={hiddenWhenFaded}>{etaText}</span
                >{/if}</span
        >
    {/if}
</div>

{#snippet estimatedTotalSize(children: import('svelte').Snippet)}<Size
        bytes={shownTotal ?? 0}
        rounded
    />{@render children()}{/snippet}
{#snippet byteRateSize(children: import('svelte').Snippet)}<Size bytes={byteRate ?? 0} rounded />{@render children()}{/snippet}
{#snippet receivingRateSize(children: import('svelte').Snippet)}<Size
        bytes={receivingRate ?? 0}
        rounded
    />{@render children()}{/snippet}

<style>
    .progress-readout {
        /* Column widths in `ch` (the digit width of the current font), each
           sized for the widest string that column can hold: "999 GB / 999 GB",
           "(100%)", "999 MB/s". `minmax` rather than a hard width so a rarer
           outlier (a byte-scale pair) grows instead of clipping. */
        --spacing-readout-amount: 16ch;
        --spacing-readout-percent: 6.5ch;
        --spacing-readout-rate: 9ch;
        /* Below this the bar reads as a smudge rather than progress, so it's
           the window's min width that gives way, not the bar. */
        --spacing-readout-bar-min: 80px;

        display: grid;
        grid-template-columns:
            auto
            minmax(var(--spacing-readout-bar-min), 1fr)
            minmax(var(--spacing-readout-amount), auto)
            minmax(var(--spacing-readout-percent), auto)
            minmax(var(--spacing-readout-rate), auto);
        align-items: center;
        gap: var(--spacing-xs) var(--spacing-sm);
        font-variant-numeric: tabular-nums;
    }

    /* A list row keeps the same five columns, tightened: a thinner bar, a lower
       bar floor, and smaller gaps. It keeps the labels too — two unlabelled bars
       stacked in a row read as a puzzle, and the units in the amounts don't
       answer it fast enough. The label column costs the queue window width, and
       `queue-window.ts`'s MIN_WIDTH pays for it. */
    .progress-readout.compact {
        --spacing-readout-bar-min: 64px;

        gap: var(--spacing-xxs) var(--spacing-xs);
    }

    .bar-label {
        color: var(--color-text-tertiary);
    }

    .amount,
    .percent,
    .rate {
        white-space: nowrap;
        text-align: right;
        color: var(--color-text-secondary);
    }

    /* Under the Size bar, the width of the readout: why its numbers are about. */
    .estimate-note {
        grid-column: 1 / -1;
        color: var(--color-text-tertiary);
    }

    /* Its own row under the bars: the bars get the width back, and an estimate
       firming up from "1h 8m left" to "56m 24s left" moves nothing else. The
       count left starts the row, the time left ends it. */
    .left {
        grid-column: 1 / 3;
        white-space: nowrap;
        color: var(--color-text-tertiary);
    }

    .time {
        grid-column: 3 / -1;
        justify-self: end;
        white-space: nowrap;
        color: var(--color-text-tertiary);
    }

    /* The readout's own width, ❌ never the text's: a long file name would push the
       bars together, and the shortening action needs a width its text doesn't set. */
    .in-use {
        grid-column: 1 / -1;
        width: 0;
        min-width: 100%;
        text-align: end;
        color: var(--color-text-tertiary);
    }

    /* The readout's own width too, so the text wraps and doesn't widen the columns. */
    .open-share {
        grid-column: 1 / -1;
        width: 0;
        min-width: 100%;
        text-align: end;
        color: var(--color-text-secondary);
    }

    /* A no-break space keeps the empty line's box, so the readout's height is
       the same before and after the estimator has something to say. A CSS
       escape, not an invisible character in the markup. */
    .eta:empty::before {
        content: '\a0';
    }

    /* The speed and time left of an operation that stands still. Only these: a notice
       in the time left's place is there to be read. */
    .rate.faded,
    .eta.faded {
        opacity: 0;
    }

    @media (prefers-reduced-motion: no-preference) {
        .rate,
        .eta {
            transition: opacity var(--transition-slow);
        }
    }

    /* A stalled readout is the one thing on the row worth noticing, and so is
       one waiting for its volume to come back. */
    .time.stalled {
        color: var(--color-text-secondary);
    }
</style>
