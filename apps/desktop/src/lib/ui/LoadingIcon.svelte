<script lang="ts">
    import ShortcutChip from '#lib/ui/ShortcutChip.svelte'
    import Spinner from '#lib/ui/Spinner.svelte'
    import ProgressBar from '#lib/ui/ProgressBar.svelte'
    import { sizeDisplayText } from '#lib/ui/size-display.js'
    import { formatInteger } from '#lib/intl/number-format.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import Trans from '#lib/intl/Trans.svelte'
    import type { ListingPhase } from '#lib/ipc/bindings.js'
    import type { Snippet } from 'svelte'
    import { waitRevealStyle } from '#lib/ui/wait-reveal.js'
    import { createReadingTagsEta } from '#lib/ui/reading-tags-eta.js'
    import { formatDuration, seconds } from '#lib/units/index.js'

    interface Props {
        openingFolder?: boolean
        loadedCount?: number
        /** Work the listing does before its first entry, with its own measure (a backup's index load). */
        phase?: ListingPhase | null
        /** Why tags are being read: the pane sorts by them, or its filter asks for one. */
        reason?: 'sort' | 'filter'
        finalizingCount?: number
        showCancelHint?: boolean
        /**
         * How far into its wait this view mounts (the pane's cover mounts it at
         * `LISTING_LOADING_DELAY_MS`), so it still appears `WAIT_REVEAL_AFTER_MS` after the wait
         * began (`wait-reveal.ts`). `0`: it mounts as the wait starts (app startup).
         */
        mountedAfterMs?: number
    }

    const {
        openingFolder = false,
        loadedCount,
        phase = null,
        reason = 'sort',
        finalizingCount,
        showCancelHint = false,
        mountedAfterMs = 0,
    }: Props = $props()

    const formatNumber = formatInteger

    /**
     * "48 MB of 312 MB", in the live rounded form a readout that moves several times a second uses.
     * An unpack whose outer archive records no size counts up alone ("48 MB"), and so does a
     * contents list only part of the archive holds: how big a part, nobody knows yet.
     */
    function amountText(p: ListingPhase): string {
        // Reading tags draws its own "Reading tags…" branch (`readingTagsAmountText`); no byte readout here.
        if (p.kind === 'readingTags') return ''
        const doneText = sizeDisplayText(p.doneBytes, true)
        if (p.kind === 'loadingIndex') {
            return tString('ui.loadingIcon.backupIndexAmount', { doneText, totalText: sizeDisplayText(p.totalBytes, true) })
        }
        if (p.totalBytes === null) return doneText
        const totalText = sizeDisplayText(p.totalBytes, true)
        return p.kind === 'readingArchive'
            ? tString('ui.loadingIcon.readingArchiveAmount', { doneText, totalText })
            : tString('ui.loadingIcon.unpackingAmount', { doneText, totalText })
    }
    const phaseAmountText = $derived(phase ? amountText(phase) : '')
    // A read or an unpack of unknown size gets a busy bar: an empty one under a climbing
    // count reads as stuck. An index with nothing to read has no fraction; an empty bar beats NaN.
    const phaseFraction = $derived.by(() => {
        if (!phase) return 0
        if (phase.kind === 'readingTags') return phase.total ? phase.done / phase.total : null
        if (phase.totalBytes === null) return null
        return phase.totalBytes ? phase.doneBytes / phase.totalBytes : 0
    })

    // "Reading tags…": a pane sorted or filtered by tags reads every row's tags before it shows its list. It
    // arrives after `listing-read-complete` on a first load, so it wins over "finalizing" below.
    const readingTags = $derived(phase?.kind === 'readingTags' ? phase : null)
    const readingTagsEta = createReadingTagsEta()
    let readingTagsEtaSeconds = $state<number | null>(null)
    $effect(() => {
        if (readingTags === null) {
            readingTagsEta.reset()
            readingTagsEtaSeconds = null
        } else {
            readingTagsEtaSeconds = readingTagsEta.push(readingTags.done, readingTags.total).etaSeconds
        }
    })
    const readingTagsAmountText = $derived(
        readingTags && readingTags.total > 0
            ? tString('ui.loadingIcon.readingTagsAmount', {
                  doneText: formatNumber(readingTags.done),
                  totalText: formatNumber(readingTags.total),
              })
            : '',
    )
    const readingTagsEtaText = $derived(
        readingTagsEtaSeconds === null
            ? null
            : tString('fileOperations.transferProgress.etaRemaining', {
                  duration: formatDuration(seconds(readingTagsEtaSeconds)),
              }),
    )
</script>

{#snippet escKeyChip(children: Snippet)}<ShortcutChip key="Esc" />{@render children()}{/snippet}

<div class="loading-container wait-reveal" style={waitRevealStyle(mountedAfterMs)}>
    <Spinner size="lg" />
    {#if readingTags}
        <!-- Polite live region holding only the label, which changes once per wait: the count and ETA
             tick many times a second and live in the progress bar's value text, so a screen reader
             says "Reading tags…" once and the numbers on request. -->
        <div class="loading-text type-description" role="status" aria-live="polite">
            {tString('ui.loadingIcon.readingTags')}
        </div>
        <div class="phase-bar">
            <ProgressBar
                value={phaseFraction}
                instant
                ariaLabel={tString('ui.loadingIcon.readingTagsAria')}
                ariaValuetext={[readingTagsAmountText, readingTagsEtaText].filter(Boolean).join(', ') || undefined}
            />
        </div>
        {#if readingTagsAmountText !== '' || readingTagsEtaText !== null}
            <div class="metadata-readout type-fine-print">
                {#if readingTagsAmountText !== ''}<span>{readingTagsAmountText}</span>{/if}
                {#if readingTagsEtaText !== null}
                    {#if readingTagsAmountText !== ''}<span class="readout-sep" aria-hidden="true">·</span>{/if}
                    <span>{readingTagsEtaText}</span>
                {/if}
            </div>
        {/if}
        <!-- Said once: the line is static for the whole wait, unlike the ticking readout above it. -->
        <div class="why-hint type-hint" role="status" aria-live="polite">{tString(reason === 'filter' ? 'ui.loadingIcon.readingTagsWhyFilter' : 'ui.loadingIcon.readingTagsWhy')}</div>
    {:else if finalizingCount !== undefined}
        <div class="loading-text type-description">
            {tString('ui.loadingIcon.finalizing', { countText: formatNumber(finalizingCount), count: finalizingCount })}
        </div>
    {:else if phase?.kind === 'readingArchive'}
        <div class="loading-text type-description">{tString('ui.loadingIcon.readingArchive', { amountText: phaseAmountText })}</div>
        <div class="phase-bar">
            <ProgressBar
                value={phaseFraction}
                ariaLabel={tString('ui.loadingIcon.readingArchiveAria')}
                ariaValuetext={phaseAmountText}
            />
        </div>
    {:else if phase?.kind === 'unpackingArchive'}
        <div class="loading-text type-description">{tString('ui.loadingIcon.unpackingArchive', { amountText: phaseAmountText })}</div>
        <div class="phase-bar">
            <ProgressBar
                value={phaseFraction}
                ariaLabel={tString('ui.loadingIcon.unpackingArchiveAria')}
                ariaValuetext={phaseAmountText}
            />
        </div>
    {:else if phase}
        <div class="loading-text type-description">{tString('ui.loadingIcon.loadingBackupIndex', { amountText: phaseAmountText })}</div>
        <div class="phase-bar">
            <ProgressBar
                value={phaseFraction}
                ariaLabel={tString('ui.loadingIcon.backupIndexAria')}
                ariaValuetext={phaseAmountText}
            />
        </div>
    {:else if loadedCount !== undefined}
        <div class="loading-text type-description">
            {tString('ui.loadingIcon.loaded', { countText: formatNumber(loadedCount), count: loadedCount })}
        </div>
    {:else if openingFolder}
        <div class="loading-text type-description">{tString('ui.loadingIcon.openingFolder')}</div>
    {:else}
        <div class="loading-text type-description">{tString('ui.loadingIcon.loading')}</div>
    {/if}
    {#if showCancelHint}
        <div class="cancel-hint type-hint">
            <Trans key="ui.loadingIcon.cancelHint" snippets={{ key: escKeyChip }} />
        </div>
    {/if}
</div>

<style>
    .loading-container {
        display: flex;
        flex-direction: column;
        align-items: center;
        justify-content: center;
        gap: var(--spacing-lg);
        width: 100%;
        height: 100%;
    }

    /* The bar is `flex: 1` inside a row; this row gives it a readable width under the text. */
    .phase-bar {
        display: flex;
        width: min(320px, 80%);
    }

    .metadata-readout {
        display: flex;
        gap: var(--spacing-xs);
        font-variant-numeric: tabular-nums;
    }

    .readout-sep {
        color: var(--color-text-quiet);
    }

    .why-hint {
        max-width: min(320px, 80%);
        text-align: center;
    }

    .cancel-hint {
        display: inline-flex;
        align-items: center;
        gap: var(--spacing-xxs);
    }
</style>
