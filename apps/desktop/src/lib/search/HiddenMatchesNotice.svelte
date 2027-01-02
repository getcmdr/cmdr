<script lang="ts">
    /**
     * "N matches are hidden in boring folders. [Show them]": the one place a search says
     * out loud that "Hide boring folders" (the scope popover's system-folder toggle, on by
     * default) kept matches out of the answer.
     *
     * Without it the toggle filtered silently, and a folder named `dist` or `build` simply
     * never turned up in results, with nothing on screen to say why. The count is the
     * backend's `hiddenInSystemDirs`: only the matches turning the toggle off brings back,
     * ❌ never `hiddenByExcludes`, which also counts the user's own `!` excludes.
     *
     * Presentational: `SearchDialog.svelte` owns the count and the action. Like
     * `CoverageNote`, the `role="status"` wrapper stays mounted and collapses when there's
     * nothing to say, so screen readers hear the next run's count.
     */
    import Button from '#lib/ui/Button.svelte'
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { formatNumber } from '#lib/file-explorer/selection/selection-info-utils.js'

    interface Props {
        /** Matches only the toggle hid in the last run; 0 renders nothing. */
        count: number
        /** Whether the count is the current text's. While it isn't, the line keeps its height and says nothing. */
        isCurrent?: boolean
        /** The full list of hidden folder names as tooltip HTML (`system-dir-tooltip.ts`). */
        folderListTooltip: string
        /** Turns the toggle off and re-runs the search. */
        onShow: () => void
    }

    const { count, isCurrent = true, folderListTooltip, onShow }: Props = $props()
</script>

<div class="hidden-matches" class:is-empty={count === 0} class:is-waiting={!isCurrent} role="status">
    {#if count > 0}
        <span class="message type-caption" use:tooltip={{ html: folderListTooltip }}>
            {tString('search.hiddenInBoringFolders.message', { count, countText: formatNumber(count) })}
        </span>
        <Button variant="secondary" size="mini" onclick={onShow}>
            {tString('search.hiddenInBoringFolders.show')}
        </Button>
    {/if}
</div>

<style>
    .hidden-matches {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        gap: var(--spacing-xs);
        padding: var(--spacing-xs) var(--spacing-dialog);
        border-bottom: 1px solid var(--color-border-subtle);
        background: var(--color-bg-secondary);
        flex-shrink: 0;
    }

    /* Hidden from the mouse and screen readers too, unlike a mere fade. */
    .hidden-matches.is-waiting > :global(*) {
        visibility: hidden;
    }

    /* Nothing to say: collapse completely. Still mounted, so the live region survives. */
    .hidden-matches.is-empty {
        padding: 0;
        border-bottom: none;
        gap: 0;
    }
</style>
