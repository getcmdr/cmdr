<script lang="ts">
    /**
     * What the progress dialog turns into when a copy or move left files behind: how much came along,
     * what stayed and why, and where the full list is. ❌ No bars: a full one would say "all of it".
     * The title and the buttons are the dialog's.
     */
    import type { RetryOf, WriteCompleteEvent } from '#lib/ipc/bindings.js'
    import LinkButton from '#lib/ui/LinkButton.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { joinSentences } from '#lib/intl/sentence-join.js'
    import TransferDoneSummary from '../transfer/TransferDoneSummary.svelte'
    import LeftFilesTree from './LeftFilesTree.svelte'
    import { leftFilesOf } from './left-files'
    import { factsOfEvent, partlyDoneSentences } from './partly-done-wording'

    interface Props {
        event: WriteCompleteEvent
        elapsedMs: number | null
        retryOf: RetryOf | null
        sourceName: string
        destinationName: string
        /** Opens the operation log on this job; absent where it isn't recorded. */
        onShowInLog?: () => void
        /** Why a Retry didn't start. */
        refusal?: string | null
    }

    const { event, elapsedMs, retryOf, sourceName, destinationName, onShowInLog, refusal = null }: Props = $props()

    const sentences = $derived(
        partlyDoneSentences(factsOfEvent(event, retryOf), { source: sourceName, destination: destinationName }),
    )
    const list = $derived(event.notTransferred ?? null)
</script>

<div class="partly-done">
    <TransferDoneSummary {event} {elapsedMs} />
    <p class="sentences selectable" role="status">{joinSentences(sentences)}</p>
    {#if list !== null && list.files > 0}
        <LeftFilesTree left={leftFilesOf(list)} />
    {/if}
    {#if refusal !== null}<p class="refusal type-small" role="alert">{refusal}</p>{/if}
    {#if onShowInLog && list !== null}
        <p class="log-link type-small">
            <LinkButton onclick={onShowInLog}>{tString('fileOperations.partlyDone.showInLog')}</LinkButton>
        </p>
    {/if}
</div>

<style>
    .partly-done {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-md);
        min-height: 0;
        margin-top: var(--spacing-md);
    }

    /* The figures line brings its own bottom margin for the plain done state. */
    .partly-done :global(.done-summary) {
        margin-bottom: 0;
    }

    .sentences,
    .refusal,
    .log-link {
        margin: 0;
    }

    .selectable {
        user-select: text;
        -webkit-user-select: text;
    }

    .refusal {
        color: var(--color-warning-text);
    }
</style>
