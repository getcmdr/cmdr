<script lang="ts">
    /**
     * The compare window's mid-screen "opening" state, shown in place of content while the open
     * pulls, reads, and diffs both files. Presentational: the page owns the latest `CompareProgress`
     * and when to show this (not at all for a quick local open).
     */
    import Button from '#lib/ui/Button.svelte'
    import ProgressBar from '#lib/ui/ProgressBar.svelte'
    import Spinner from '#lib/ui/Spinner.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { formatByteSize } from '#lib/units/index.js'
    import type { CompareProgress } from '#lib/tauri-commands/index.js'

    interface Props {
        /** The latest progress event, `null` before the first one lands. */
        progress: CompareProgress | null
        onCancel: () => void
    }

    const { progress, onCancel }: Props = $props()

    const title = $derived.by(() => {
        switch (progress?.stage) {
            case 'opening':
                return progress.side === 'left' ? tString('compare.open.openingLeft') : tString('compare.open.openingRight')
            case 'reading':
                return progress.side === 'left' ? tString('compare.open.readingLeft') : tString('compare.open.readingRight')
            case 'scanning':
                return tString('compare.open.scanning')
            case 'diffing':
            case undefined:
                return tString('compare.open.diffing')
        }
    })

    /** Bytes handled and in total, when the stage counts them; `bytesTotal` is `null` for an unsized pull. */
    const bytes = $derived(
        progress && progress.stage !== 'diffing' ? { done: progress.bytesDone, total: progress.bytesTotal } : null,
    )
    const fraction = $derived(bytes && bytes.total !== null && bytes.total > 0 ? Math.min(1, bytes.done / bytes.total) : null)
</script>

<div class="open-progress" role="status">
    <p class="open-progress-title">{title}</p>
    {#if bytes && fraction !== null && bytes.total !== null}
        <div class="open-progress-bar">
            <ProgressBar value={fraction} ariaLabel={title} />
        </div>
        <p class="open-progress-bytes">
            {tString('compare.open.progress', {
                doneText: formatByteSize(bytes.done),
                totalText: formatByteSize(bytes.total),
            })}
        </p>
    {:else}
        <Spinner size="md" />
    {/if}
    <Button variant="secondary" onclick={onCancel}>{tString('compare.open.cancel')}</Button>
</div>

<style>
    .open-progress {
        display: flex;
        flex: 1;
        flex-direction: column;
        align-items: center;
        justify-content: center;
        gap: var(--spacing-md);
        padding: var(--spacing-xl);
        text-align: center;
    }

    .open-progress-title {
        max-width: 100%;
        margin: 0;
        font-size: var(--font-size-md);
        color: var(--color-text-primary);
        overflow-wrap: anywhere;
    }

    .open-progress-bar {
        display: flex;
        width: min(320px, 80%);
    }

    .open-progress-bytes {
        margin: 0;
        font-size: var(--font-size-sm);
        font-variant-numeric: tabular-nums;
        color: var(--color-text-secondary);
    }
</style>
