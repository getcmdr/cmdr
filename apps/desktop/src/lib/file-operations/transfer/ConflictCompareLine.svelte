<script lang="ts">
    /**
     * The clash prompt's "Compare contents" line: the button, then the running bar
     * with its stop, then the verdict (with "Skip all identical" when the two are the
     * same). A view of `conflict-compare-state.svelte.ts`, which the prompt owns
     * because its letter keys read the same state.
     */
    import { untrack } from 'svelte'
    import Icon from '#lib/ui/Icon.svelte'
    import Button from '#lib/ui/Button.svelte'
    import ProgressBar from '#lib/ui/ProgressBar.svelte'
    import Spinner from '#lib/ui/Spinner.svelte'
    import LiveAnnouncer from '#lib/ui/LiveAnnouncer.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { CONFLICT_KEYS } from '../decision-keys'
    import { compareFraction } from './conflict-compare-view'
    import type { ConflictCompareState } from './conflict-compare-state.svelte'

    interface Props {
        compare: ConflictCompareState
        /** The clash on screen, so a verdict is spoken once per clash. */
        conflictId: number
        /** A resolution IPC is in flight: every button waits. */
        isResolvingConflict: boolean
        /** Skips this clash, and every later one whose two files hold the same bytes. */
        onSkipAllIdentical: () => void
    }

    const { compare, conflictId, isResolvingConflict, onSkipAllIdentical }: Props = $props()

    let announcer: { announce(message: string): void } | undefined = $state()
    /** The verdict last spoken, per clash, so a re-render never repeats it. */
    let announcedVerdict: string | null = null
    $effect(() => {
        const text = compare.verdictText
        if (text === null) return
        const said = `${String(conflictId)}:${text}`
        if (said === announcedVerdict) return
        announcedVerdict = said
        untrack(() => {
            announcer?.announce(text)
        })
    })
</script>

{#snippet showDifferencesButton()}
    {#if compare.canShowDifferences}
        <Button
            variant="secondary"
            size="mini"
            onclick={compare.showDifferences}
            disabled={isResolvingConflict}
            keyHint={CONFLICT_KEYS.showDifferences}
            aria-keyshortcuts={CONFLICT_KEYS.showDifferences}
            tooltipContent={tString('fileOperations.transferProgress.showDifferencesTooltip')}
        >
            {tString('fileOperations.transferProgress.showDifferences')}
        </Button>
    {/if}
{/snippet}

<!-- Are the two the same file? Asked on request, since it reads both whole
     (`conflict-compare-view.ts` says when it's offered). The other answers stay
     live throughout: answering stops a running comparison. -->
{#if compare.view.kind !== 'unavailable' || compare.canShowDifferences}
    <div class="conflict-compare type-small" data-compare-state={compare.view.kind}>
        {#if compare.view.kind === 'idle' || compare.view.kind === 'running'}
            {#if compare.view.kind === 'running'}
                <span class="compare-progress-text">{compare.progressText}</span>
                {#if compare.view.totalBytes === null}
                    <Spinner size="sm" />
                {:else}
                    <span class="compare-progress-bar">
                        <ProgressBar
                            value={compareFraction(compare.view)}
                            size="sm"
                            ariaLabel={tString('fileOperations.transferProgress.compareProgressAria')}
                            ariaValuetext={compare.progressText}
                        />
                    </span>
                {/if}
            {/if}
            <Button
                variant="secondary"
                size="mini"
                onclick={compare.toggle}
                disabled={isResolvingConflict || compare.requestPending}
                keyHint={CONFLICT_KEYS.compare}
                aria-keyshortcuts={CONFLICT_KEYS.compare}
            >
                {compare.view.kind === 'running'
                    ? tString('fileOperations.transferProgress.compareStop')
                    : tString('fileOperations.transferProgress.compareContents')}
            </Button>
            {@render showDifferencesButton()}
        {:else if compare.view.kind === 'unavailable'}
            {@render showDifferencesButton()}
        {:else}
            <span
                class="compare-verdict"
                class:same={compare.view.kind === 'same'}
                class:differs={compare.view.kind === 'differs'}
                class:unreadable={compare.view.kind === 'unreadable'}
            >
                {#if compare.view.kind === 'same'}
                    <span class="compare-verdict-icon" aria-hidden="true"><Icon name="circle-check" size={14} /></span>
                {:else if compare.view.kind === 'unreadable'}
                    <span class="compare-verdict-icon" aria-hidden="true"><Icon name="circle-alert" size={14} /></span>
                {/if}
                {compare.verdictText}
            </span>
            {#if compare.view.kind === 'same'}
                <Button
                    variant="secondary"
                    size="mini"
                    onclick={onSkipAllIdentical}
                    disabled={isResolvingConflict}
                    keyHint={CONFLICT_KEYS.skipAllIdentical}
                    aria-keyshortcuts={CONFLICT_KEYS.skipAllIdentical}
                    tooltipContent={tString('fileOperations.transferProgress.skipAllIdenticalTooltip')}
                >
                    {tString('fileOperations.transferProgress.skipAllIdentical')}
                </Button>
            {/if}
            {@render showDifferencesButton()}
        {/if}
    </div>
{/if}
<!-- Mounted with the prompt and empty, so its first message is heard. -->
<LiveAnnouncer bind:this={announcer} />

<style>
    /* One centered line between the size rows and the answers. Contained like the
       text above it, so a long translation wraps instead of widening the dialog. */
    .conflict-compare {
        contain: inline-size;
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        justify-content: center;
        gap: var(--spacing-sm);
        margin: calc(-1 * var(--spacing-sm)) 0 var(--spacing-lg);
    }

    @supports not (contain: inline-size) {
        .conflict-compare {
            width: 0;
            min-width: 100%;
        }
    }

    .compare-progress-text {
        color: var(--color-text-secondary);
    }

    .compare-progress-bar {
        display: flex;
        width: 120px;
    }

    .compare-verdict {
        display: inline-flex;
        align-items: center;
        gap: var(--spacing-xs);
        font-weight: var(--font-weight-medium);
    }

    .compare-verdict.differs {
        color: var(--color-text-secondary);
    }

    .compare-verdict.unreadable {
        color: var(--color-warning-text);
    }

    .compare-verdict-icon {
        display: inline-flex;
    }

    .compare-verdict.same .compare-verdict-icon {
        color: var(--color-allow);
    }
</style>
