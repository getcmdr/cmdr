<script lang="ts">
    /**
     * The strip under the results: what the last run found, and, while a live run streams, its
     * progress strip: the count, the walk's own progress, where it has got to, and the way to
     * stop it.
     *
     * Always in the DOM so the `aria-live` region survives every state change and announces the
     * next status; it collapses to nothing (no border, no padding, no height) whenever it has
     * nothing to say, which keeps the results well from ending in an empty bordered strip while a
     * search runs. Collapsing rather than unmounting also means the dialog's height doesn't jump
     * when the bar has something to report again.
     */
    import Button from '#lib/ui/Button.svelte'
    import { pathParam, tString } from '#lib/intl/messages.svelte.js'
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import { useShortenMiddle } from '#lib/utils/shorten-middle-action.js'
    import { createAnnouncementThrottle, liveWaitElapsed, liveWalkProgress, type LiveRunView } from './query-stream'

    interface Props {
        /** The visible sentence, or `''` when the content area is already saying it. */
        statusText: string
        /** What a screen reader hears: `statusText`, or the content the bar is quiet about. */
        spokenStatus: string
        /** Keep the bar's height with nothing in it: the rows above are waiting for their successors. */
        held?: boolean
        live: LiveRunView | null
        /** A live run is still going, so rows and counts are still arriving. */
        streaming: boolean
        /** Stops the running live search. Absent when there's nothing to stop. */
        onStopLive?: () => void
    }

    const { statusText, spokenStatus, held = false, live, streaming, onStopLive }: Props = $props()

    /** The walk's own progress, beside the count. Empty unless a walk is what's running. */
    const walkProgress = $derived(live === null ? '' : liveWalkProgress(live))

    // A waiting run reports no count and no folder of its own, so an elapsed reading is
    // the only thing on screen that moves. Ticking is scoped to the waiting phase: no
    // other phase reads `waitNow`, so nothing else re-renders on it.
    let waitNow = $state(Date.now())
    const isWaiting = $derived(live !== null && live.running && live.phase === 'waitingForAnotherWalk')
    $effect(() => {
        if (!isWaiting) return
        waitNow = Date.now()
        const timer = setInterval(() => (waitNow = Date.now()), 1000)
        return () => { clearInterval(timer); }
    })
    const waitElapsed = $derived(live === null ? '' : liveWaitElapsed(live, waitNow))

    /**
     * What the live region actually says. A live run emits a batch every 100 ms; announcing
     * each one floods a screen reader with numbers, and an axe audit sees nothing wrong with
     * it. So the region gets a throttled copy while the visible text updates freely, plus one
     * guaranteed announcement when the run ends.
     */
    const announcer = createAnnouncementThrottle()
    let announcement = $state('')
    $effect(() => {
        if (announcer.offer(spokenStatus, !streaming)) announcement = announcer.text
    })
</script>

<!-- The `aria-live` region is the INNER span, carrying a throttled copy, because the visible
     numbers move ten times a second and a screen reader can't be asked to read that. -->
<!-- `data-live-phase` names the phase a stalled run is sitting in, so a test (or a bug
     report) says WHICH wait it died in rather than "the button never enabled". The union
     is typed (`query-stream.ts`), which keeps readers off the localized status copy that
     `cmdr/no-error-string-match` forbids matching on. -->
<div class="status-bar" class:is-empty={!statusText && !streaming && !held} data-live-phase={live?.phase ?? 'idle'}>
    <span class="status-text">{statusText || (held ? '\u00a0' : '')}</span>
    {#if walkProgress || waitElapsed}
        <span class="status-progress">{walkProgress || waitElapsed}</span>
    {/if}
    {#if streaming && live?.currentPath}
        <span
            class="status-path"
            aria-label={isWaiting
                ? tString('queryUi.results.live.waitingOnPathAria', { path: pathParam(live.currentPath) })
                : tString('queryUi.results.live.scanningAria', { path: pathParam(live.currentPath) })}
            use:useShortenMiddle={{ text: live.currentPath, preferBreakAt: '/', startRatio: 0.3 }}
        ></span>
    {/if}
    {#if streaming && onStopLive}
        <span class="status-stop" use:tooltip={tString('queryUi.results.live.stopTooltip')}>
            <Button variant="secondary" size="mini" onclick={onStopLive} keyHint="Esc">
                {tString('queryUi.results.live.stop')}
            </Button>
        </span>
    {/if}
    <span class="sr-only" aria-live="polite">{announcement}</span>
</div>

<style>
    /* Status bar closes the results zone: same surface as the list, separated by a
       hairline rather than a surface change (it reports ON the list, it isn't chrome). */
    .status-bar {
        display: flex;
        align-items: center;
        gap: var(--spacing-sm);
        padding: var(--spacing-xs) var(--spacing-md);
        background: var(--color-bg-primary);
        border-top: 1px solid var(--color-border-subtle);
        color: var(--color-text-tertiary);
        flex-shrink: 0;
    }

    /* Nothing to report: zero it out. `overflow: hidden` clips the (empty) text box, the
       transparent border keeps the 1px so the surrounding boxes don't shift by a hairline
       when the text comes back, and the element stays rendered for `aria-live`. */
    .status-bar.is-empty {
        padding-block: 0;
        height: 0;
        border-top-color: transparent;
        overflow: hidden;
    }

    .status-text {
        user-select: none;
        white-space: nowrap;
    }

    /* The walk's own progress, quieter than the match count it rides beside. */
    .status-progress {
        user-select: none;
        white-space: nowrap;
        color: var(--color-text-tertiary);
    }

    /* Where the walk has got to. It takes whatever room is left and mid-truncates, so a
       deep path can't push the Stop button off the end of the bar. */
    .status-path {
        flex: 1 1 auto;
        min-width: 0;
        color: var(--color-text-tertiary); /* allowed-typography: monospace path: no named style */
        font-family: var(--font-mono);
        font-size: var(--font-size-xs); /* allowed-typography: monospace path: no named style */
        white-space: nowrap;
        overflow: hidden;
    }

    /* Pinned right: the way out of a search that's taking too long stays in one place
       whether or not there's a path to show. */
    .status-stop {
        margin-left: auto;
        display: inline-flex;
        align-items: center;
    }
</style>
